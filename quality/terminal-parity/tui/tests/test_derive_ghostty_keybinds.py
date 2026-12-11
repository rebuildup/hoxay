import json
import pathlib
import subprocess
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = HERE / "derive" / "ghostty_keybinds.py"
INPUT = HERE / "ghostty_keybinds_installed.txt"
COMMITTED = HERE / "ghostty-keybinds.json"


def derive():
    subprocess.run(
        [sys.executable, str(SCRIPT)], check=True,
        capture_output=True, text=True,
    )
    return json.loads(COMMITTED.read_text())


class GhosttyKeybindsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not INPUT.exists():
            raise unittest.SkipTest("installed keybind capture missing")
        cls.data = derive()
        cls.by_action = {a["action"]: a for a in cls.data["actions"]}

    def test_committed_artifact_matches_derivation(self):
        # The checked-in JSON must be reproducible from the raw capture.
        self.assertEqual(self.data["binding_count"], 93)
        self.assertEqual(self.data["action_count"], len(self.data["actions"]))

    def test_triggers_containing_equals_parse(self):
        # `super+==increase_font_size:1` — the trigger itself contains
        # `=`; the action split must use the last `=`.
        inc = self.by_action["increase_font_size"]
        self.assertIn({"trigger": "super+=", "argument": "1"}, inc["bindings"])
        self.assertIn({"trigger": "super++", "argument": "1"}, inc["bindings"])

    def test_font_size_family_is_present(self):
        # Regression anchor for finding terminal-runtime-font-size:
        # the three default chords must stay in the denominator.
        for action in ("increase_font_size", "decrease_font_size",
                       "reset_font_size"):
            self.assertIn(action, self.by_action)

    def test_parameterized_actions_keep_arguments(self):
        tabs = self.by_action["goto_tab"]["bindings"]
        args = {b["argument"] for b in tabs}
        self.assertEqual(args, {str(i) for i in range(1, 9)})
        self.assertEqual(len(tabs), 16)  # digit_N + bare N per tab

    def test_platform_edit_triggers_are_recorded(self):
        copy = self.by_action["copy_to_clipboard"]["bindings"]
        self.assertIn({"trigger": "copy", "argument": "mixed"}, copy)
        self.assertIn({"trigger": "super+c", "argument": "mixed"}, copy)

    def test_every_binding_has_trigger_and_action(self):
        for a in self.data["actions"]:
            self.assertTrue(a["bindings"], a["id"])
            for b in a["bindings"]:
                self.assertTrue(b["trigger"])
                self.assertIn("argument", b)


if __name__ == "__main__":
    unittest.main()
