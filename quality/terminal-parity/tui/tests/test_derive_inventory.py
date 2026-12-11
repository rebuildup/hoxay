import copy
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "derive"))

from inventory import parse_modes


class ModeTests(unittest.TestCase):
    def test_editor_binding_is_not_invented_as_copy_mode(self):
        modes = parse_modes({"edit_scrollback": "prefix+e"})
        self.assertIsNone(modes["copy_mode"]["default_binding"])
        self.assertEqual(modes["copy_mode"]["binding_evidence"], "NOT_EXPOSED_BY_DEFAULT_CONFIG")

    def test_copy_mode_uses_its_own_exposed_binding(self):
        modes = parse_modes({"copy_mode": "prefix+[", "edit_scrollback": "prefix+e"})
        self.assertEqual(modes["copy_mode"]["default_binding"], "prefix+[")
        self.assertEqual(modes["copy_mode"]["binding_evidence"], "DEFAULT_CONFIG")

    def test_unbound_and_absent_are_different(self):
        modes = parse_modes({"copy_mode": ""})
        self.assertEqual(modes["copy_mode"]["default_binding"], "")
        self.assertEqual(modes["copy_mode"]["binding_evidence"], "DEFAULT_CONFIG")

    def test_derivation_preserves_raw_input(self):
        raw = {"prefix": "ctrl+a", "new_tab": "prefix+c"}
        before = copy.deepcopy(raw)
        parse_modes(raw)
        self.assertEqual(raw, before)


if __name__ == "__main__":
    unittest.main()
