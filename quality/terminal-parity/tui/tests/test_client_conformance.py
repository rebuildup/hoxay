import json
import pathlib
import unittest

HERE = pathlib.Path(__file__).resolve().parent.parent
DENOMINATOR = HERE / "client-actions.json"
CONFORMANCE = HERE / "conformance" / "client-actions.json"
SURFACES = HERE / "conformance" / "surfaces.json"

STATUSES = {
    "IMPLEMENTED",
    "APP_EQUIVALENT",
    "APP_EQUIVALENT_PARTIAL",
    "PARTIAL",
    "MISSING",
    "MISSING_TRACKED",
    "NOT_APPLICABLE",
    "NOT_ESTABLISHED",
}


class ClientConformanceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.denominator = json.loads(DENOMINATOR.read_text())
        cls.conf = json.loads(CONFORMANCE.read_text())
        cls.by_variant = {a["variant"]: a for a in cls.conf["actions"]}

    def test_every_denominator_action_is_adjudicated(self):
        variants = {a["variant"] for a in self.denominator["actions"]}
        self.assertEqual(len(variants), self.denominator["action_count"])
        self.assertEqual(set(self.by_variant), variants)

    def test_statuses_and_evidence_are_well_formed(self):
        for action in self.conf["actions"]:
            with self.subTest(variant=action["variant"]):
                self.assertIn(action["cpui_status"], STATUSES)
                self.assertIn(action["electron_status"], STATUSES)
                self.assertTrue(action["evidence"], "evidence required")
                self.assertEqual(action["native_verdict"], "NOT_RUN")

    def test_known_defects_are_tracked_not_silent(self):
        tracked = {
            a["variant"]
            for a in self.conf["actions"]
            if a["cpui_status"] == "MISSING_TRACKED"
        }
        # #1264 resize mode family, #1265 copy mode, #1006-frozen worktrees
        for variant in (
            "EnterResizeMode",
            "ResizePaneLeft",
            "ResizePaneDown",
            "ResizePaneUp",
            "ResizePaneRight",
            "CopyMode",
            "NewWorktree",
            "OpenWorktree",
            "RemoveWorktree",
        ):
            self.assertIn(variant, tracked)


class SurfacesConformanceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.surfaces = json.loads(SURFACES.read_text())

    def test_plugin_action_denominator_is_complete(self):
        rows = self.surfaces["plugin_actions"]["rows"]
        ids = {r["action"] for r in rows}
        self.assertEqual(len(rows), 10)
        for expected in (
            "rebuildup.inbox/settle",
            "rebuildup.inbox/restore",
            "rebuildup.inbox/snooze",
            "rebuildup.checkpoints/create",
            "rebuildup.git/status",
            "rebuildup.git/files",
            "rebuildup.git/log",
            "rebuildup.git/compare",
            "rebuildup.git/project",
            "rebuildup.handoff/open",
        ):
            self.assertIn(expected, ids)

    def test_mouse_rows_are_adjudicated(self):
        rows = self.surfaces["mouse"]["rows"]
        self.assertGreaterEqual(len(rows), 8)
        for row in rows:
            with self.subTest(surface=row["surface"]):
                self.assertIn(row["cpui_status"], STATUSES)
                self.assertIn(row["electron_status"], STATUSES)
                self.assertTrue(row["evidence"])

    def test_overlay_key_handler_rows_are_adjudicated(self):
        rows = self.surfaces["overlay_key_handlers"]["rows"]
        self.assertGreaterEqual(len(rows), 8)
        for row in rows:
            with self.subTest(overlay=row["overlay"]):
                self.assertIn(row["cpui_status"], STATUSES)
                self.assertIn(row["electron_status"], STATUSES)
                self.assertTrue(row["evidence"])

    def test_config_and_custom_command_surfaces_recorded(self):
        self.assertTrue(self.surfaces["custom_commands"]["rows"])
        families = {r["family"] for r in self.surfaces["config_families"]["rows"]}
        self.assertIn("keys.* (all BindingConfig)", families)


if __name__ == "__main__":
    unittest.main()
