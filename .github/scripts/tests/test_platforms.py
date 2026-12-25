import sys
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import platforms  # noqa: E402

PLAN = {
    "ubuntu_clippy": "-p a",
    "ubuntu_build": "-p a",
    "ubuntu_test": "-p a",
    "ubuntu_doctest": True,
    "ubuntu_skip": False,
    "macos_skip": True,
    "windows_clippy": "-p b",
    "windows_skip": False,
    "tray_dev": True,
    "registry_tool_skip": False,
}


class PickTests(unittest.TestCase):
    def test_each_platform_reads_its_own_part_of_the_plan(self):
        linux = platforms.pick("linux", PLAN)
        self.assertEqual(
            (linux["clippy"], linux["doctest"], linux["has_work"], linux["tray_dev"], linux["registry_tool_skip"]),
            ("-p a", True, True, True, False),
        )
        windows = platforms.pick("windows", PLAN)
        self.assertEqual(
            (windows["clippy"], windows["has_work"], windows["tray_dev"], windows["registry_tool_skip"]),
            ("-p b", True, False, True),
        )
        self.assertFalse(platforms.pick("macos", PLAN)["has_work"])

    def test_a_plan_that_does_not_say_skip_has_work(self):
        self.assertTrue(platforms.pick("linux", {})["has_work"])

    def test_booleans_reach_the_workflow_in_lower_case(self):
        self.assertEqual([platforms.rendered(value) for value in [True, False, "-p a"]], ["true", "false", "-p a"])


class RunTests(unittest.TestCase):
    def test_keeps_the_newest_run_of_each_workflow(self):
        runs = [
            {"id": 3, "path": ".github/workflows/ci-linux.yml@refs/heads/x"},
            {"id": 1, "path": ".github/workflows/ci-linux.yml"},
            {"id": 2, "path": ".github/workflows/ci.yml"},
            {"id": 9, "path": ".github/workflows/release.yml"},
        ]
        newest = platforms.newest_per_workflow(runs)
        self.assertEqual({key: run["id"] for key, run in newest.items()}, {"core": 2, "linux": 3})


class ReusedQueueRunTests(unittest.TestCase):
    def reused(self, statuses: list[str], verdict) -> tuple[bool, int]:
        answers = iter(statuses)
        waits = []

        def head_runs(repo, sha, event):
            return [
                {"name": "tests macos", "status": next(answers)},
                {"name": "tests linux", "status": "in_progress"},
            ]

        with mock.patch.object(platforms, "head_runs", head_runs):
            with mock.patch.object(platforms.queue_verdict, "landed_verdict", side_effect=verdict) as landed:
                with mock.patch("sys.stderr"):
                    result = platforms.reused_queue_run("o/r", "s", "tests macos", sleep=waits.append, clock=lambda: 0)
        landed.assert_called_once_with("o/r", "s", "tests macos")
        return result, len(waits)

    def test_waits_for_its_own_queue_run_and_takes_its_verdict(self):
        self.assertEqual(self.reused(["queued", "in_progress", "completed"], [True]), (True, 2))
        self.assertEqual(self.reused(["completed"], [False]), (False, 0))

    def test_a_verdict_that_cannot_be_read_runs_the_full_workflow(self):
        self.assertEqual(self.reused(["completed"], RuntimeError("HTTP 500")), (False, 0))


if __name__ == "__main__":
    unittest.main()
