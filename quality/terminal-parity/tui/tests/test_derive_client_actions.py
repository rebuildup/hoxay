import json
import os
import pathlib
import subprocess
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = HERE / "derive" / "client_actions.py"
HERDR = os.environ.get("HERDR_SOURCE", "")


def derive():
    with tempfile.TemporaryDirectory() as tmp:
        out = pathlib.Path(tmp) / "client-actions.json"
        subprocess.run(
            ["python3", str(SCRIPT), "--herdr-source", HERDR, "--out", str(out)],
            check=True, capture_output=True, text=True,
        )
        return json.loads(out.read_text())


class ClientActionsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not pathlib.Path(HERDR, ".git").exists():
            raise unittest.SkipTest("pinned herdr source not checked out")
        cls.data = derive()
        cls.by_variant = {a["variant"]: a for a in cls.data["actions"]}

    def test_every_keybind_action_variant_is_enumerated(self):
        # 52 variants in src/input/keybindings.rs at the pinned commit,
        # including the three parameterized indexed actions.
        self.assertEqual(self.data["action_count"], 52)
        self.assertEqual(len(self.by_variant), 52)
        for name in ("SwitchWorkspace", "SwitchTab", "FocusAgent"):
            self.assertIn(name, self.by_variant)
            self.assertIsNotNone(self.by_variant[name]["parameter"])

    def test_copy_mode_and_edit_scrollback_are_distinct(self):
        # Regression for the #640-era mislabel: copy_mode is prefix+[
        # while edit_scrollback is the separate prefix+e action.
        self.assertEqual(self.by_variant["CopyMode"]["default_binding"], "prefix+[")
        self.assertEqual(self.by_variant["EditScrollback"]["default_binding"], "prefix+e")
        self.assertNotEqual(
            self.by_variant["CopyMode"]["binding_field"],
            self.by_variant["EditScrollback"]["binding_field"],
        )

    def test_unbound_by_default_is_distinguished_from_bound(self):
        # BindingConfig::empty()/default() fields carry no default label;
        # they must not be recorded as bound.
        for variant in ("ClearPane", "LastPane", "MoveTabPrevious",
                        "MoveTabNext", "PreviousWorkspace", "NextWorkspace",
                        "ResizePaneLeft", "OpenWorktree", "RemoveWorktree"):
            self.assertIsNone(self.by_variant[variant]["default_binding"], variant)
        for variant in ("NewTab", "ClosePane", "Zoom", "ToggleSidebar"):
            self.assertIsNotNone(self.by_variant[variant]["default_binding"], variant)

    def test_navigate_bindings_are_separate_from_actions(self):
        fields = self.data["navigate_bindings"]["fields"]
        self.assertEqual(fields["navigate_pane_left"], "h")
        self.assertEqual(fields["navigate_pane_right"], "l")
        self.assertEqual(fields["navigate_workspace_up"], "up")
        # Navigate keys must not appear as KeybindAction variants.
        for variant in self.by_variant:
            self.assertFalse(variant.startswith("Navigate"))

    def test_source_identity_is_pinned(self):
        self.assertEqual(
            self.data["source"]["commit"],
            "2ecf19a92fc3a7fff75b6ce3655ef04f4625ec01",
        )
        self.assertEqual(self.data["source"]["version"], "0.9.5")


if __name__ == "__main__":
    unittest.main()
