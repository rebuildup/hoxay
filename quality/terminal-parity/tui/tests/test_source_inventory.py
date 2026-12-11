import sys
import unittest
import pathlib

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "derive"))

from source_inventory import declarations


class DeclarationTests(unittest.TestCase):
    def test_rust_fields_include_unbound_actions(self):
        text = """pub struct Keybinds {
    pub copy_mode: ActionKeybinds,
    pub swap_pane_left: ActionKeybinds,
    pub custom_commands: Vec<CustomCommandKeybind>,
}
"""
        entries = declarations(text, "pub struct Keybinds {", r"    pub (\w+):")
        self.assertEqual([e["name"] for e in entries], ["copy_mode", "swap_pane_left", "custom_commands"])
        self.assertEqual([e["line"] for e in entries], [2, 3, 4])

    def test_zig_actions_exclude_nested_fields_and_declarations(self):
        text = """pub const Action = union(enum) {
    ignore,
    increase_font_size: f32,
    pub const Nested = struct {
        field: bool,
    };
    pub fn run() void {
        var local: bool = true;
    }
};
"""
        entries = declarations(text, "pub const Action = union(enum) {", r"    ([a-z][a-z0-9_]*)(?:[:,])")
        self.assertEqual([e["name"] for e in entries], ["ignore", "increase_font_size"])

    def test_missing_changed_or_duplicate_header_fails(self):
        for text in ("", "enum Mode {\n    Terminal,\n}\n" * 2):
            with self.assertRaises(ValueError):
                declarations(text, "enum Mode {", r"    (\w+),")

    def test_empty_or_duplicate_members_fail(self):
        for body in ("", "    Terminal,\n    Terminal,\n"):
            with self.assertRaises(ValueError):
                declarations("enum Mode {\n" + body + "}\n", "enum Mode {", r"    (\w+),")


if __name__ == "__main__":
    unittest.main()
