"""Machine-check the 41-RPC herdr-TUI denominator against rpc_surface adjudication.

The denominator is the set of api::schema::Method variants constructed by
herdr's TUI client (src/client/, test modules excluded) at 2ecf19a9, mapped
to wire names via the schema operation() table. This test proves the
conformance ledger adjudicates exactly that set — no more, no fewer.
"""

import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SURFACES = ROOT / "conformance" / "surfaces.json"
CLIENT_ACTIONS = ROOT / "conformance" / "client-actions.json"

EXPECTED_RPC = {
    "client_shell.surface.set",
    "command.invoke",
    "integration.install",
    "integration.list",
    "layout.set_split_ratio",
    "pane.clear",
    "pane.close",
    "pane.copy_motion",
    "pane.copy_search",
    "pane.edit_scrollback",
    "pane.focus",
    "pane.focus_direction",
    "pane.input.set",
    "pane.link.activate",
    "pane.link.resolve",
    "pane.rename",
    "pane.resize",
    "pane.scroll",
    "pane.selection.read",
    "pane.split",
    "pane.swap",
    "pane.zoom",
    "product_announcement.dismiss",
    "release_notes.dismiss",
    "server.reload_config",
    "tab.close",
    "tab.create",
    "tab.focus",
    "tab.move",
    "tab.rename",
    "workspace.close",
    "workspace.create",
    "workspace.focus",
    "workspace.list",
    "workspace.move",
    "workspace.move_block",
    "workspace.rename",
    "worktree.create",
    "worktree.list",
    "worktree.open",
    "worktree.remove",
}

STATUSES = {"IMPLEMENTED", "PARTIAL", "APP_EQUIVALENT", "MISSING", "MISSING_TRACKED", "NOT_APPLICABLE"}


def load():
    return json.loads(SURFACES.read_text())


class RpcCoverageTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.doc = load()
        cls.section = cls.doc["rpc_surface"]
        cls.rows = cls.section["rows"]
        cls.actions = {a["id"] for a in json.loads(CLIENT_ACTIONS.read_text())["actions"]}

    def test_denomination_matches_rows(self):
        self.assertEqual(self.section["denominator"]["total"], 41)
        self.assertEqual(self.section["denominator"]["production"], 40)
        self.assertEqual(len(self.rows), 41)
        variants = [r["variant"] for r in self.rows]
        rpcs = [r["rpc"] for r in self.rows]
        self.assertEqual(len(set(variants)), 41)
        self.assertEqual(len(set(rpcs)), 41)
        self.assertEqual(set(rpcs), EXPECTED_RPC)

    def test_test_only_classification(self):
        test_only = [r["variant"] for r in self.rows if r["reach"] == "test-only"]
        self.assertEqual(test_only, self.section["denominator"]["test_only"])
        self.assertEqual(len(test_only), 1)

    def test_row_schema(self):
        for r in self.rows:
            self.assertIn(r["cpui_status"], STATUSES, r["variant"])
            self.assertIn(r["electron_status"], STATUSES, r["variant"])
            self.assertTrue(r.get("evidence"), r["variant"])
            if "MISSING_TRACKED" in (r["cpui_status"], r["electron_status"]):
                self.assertIn("issue", r, r["variant"])
            for ref in r.get("refs", []):
                self.assertTrue(self.ref_resolves(ref), f"{r['variant']}: {ref}")

    def ref_resolves(self, ref):
        if ref.startswith("client-actions:"):
            return ref.split(":", 1)[1] in self.actions
        if ref.startswith("surfaces:mouse.rows["):
            idx = int(ref.rsplit("[", 1)[1].rstrip("]"))
            return 0 <= idx < len(self.doc["mouse"]["rows"])
        if ref.startswith("surfaces:custom_commands.rows["):
            idx = int(ref.rsplit("[", 1)[1].rstrip("]"))
            return 0 <= idx < len(self.doc["custom_commands"]["rows"])
        if ref.startswith("rpc_surface:notes."):
            return ref.rsplit(".", 1)[1] in self.section["adjudication_notes"]
        if ref.startswith(("issue:", "pr:")):
            return ref.split(":", 1)[1].isdigit()
        return False


if __name__ == "__main__":
    unittest.main()
