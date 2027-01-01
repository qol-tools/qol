import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import platforms  # noqa: E402
import plugin_version  # noqa: E402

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


class LastGreenTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.git("init", "-q", "-b", "main")
        self.commits = [self.commit(f"feat: change {number}") for number in range(4)]
        self.bump = self.commit(plugin_version.VERSION_BUMP_SUBJECT)
        self.head = self.commit("feat: newest")

    def git(self, *args) -> str:
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "core.hooksPath=/dev/null"]
        result = subprocess.run(
            ["git", *identity, *args], cwd=self.root, check=True, capture_output=True, text=True
        )
        return result.stdout.strip()

    def commit(self, subject: str) -> str:
        self.git("commit", "-q", "--allow-empty", "-m", subject)
        return self.git("rev-parse", "HEAD")

    def reuse(self, green: list[str], queued: set[str], waited: bool = True, bumps=None):
        with mock.patch.object(platforms, "green_push_commits", return_value=set(green)):
            with mock.patch.object(platforms, "reused_queue_run", return_value=waited):
                with mock.patch.object(
                    platforms.queue_verdict, "landed_verdict", side_effect=lambda repo, sha, workflow: sha in queued
                ):
                    with mock.patch.object(platforms, "version_bump", side_effect=lambda root, sha: sha in (bumps or [self.bump])):
                        with mock.patch("sys.stderr"):
                            return platforms.push_reuse("o/r", self.root, self.head, "tests macos", "macos")

    def test_the_base_is_the_newest_commit_whose_push_run_passed(self):
        first, second, third, fourth = self.commits
        self.assertEqual(self.reuse([first, third], {fourth}), (True, third))
        self.assertEqual(self.reuse([first], set()), (False, first))

    def test_no_passed_push_run_plans_the_whole_workspace(self):
        self.assertEqual(self.reuse([], set(self.commits)), (False, ""))

    def test_a_queue_verdict_counts_only_when_every_commit_since_the_base_has_one(self):
        first, second, third, fourth = self.commits
        self.assertEqual(self.reuse([first], {second, third, fourth}), (True, first))
        self.assertEqual(self.reuse([first], {second, fourth}), (False, first))
        self.assertEqual(self.reuse([first], {second, third, fourth}, waited=False), (False, first))

    def test_a_version_bump_is_never_the_base_and_needs_no_queue_run(self):
        first, second, third, fourth = self.commits
        self.assertEqual(self.reuse([first, self.bump], {second, third, fourth}), (True, first))

    def test_a_commit_that_only_reads_like_a_bump_needs_a_queue_run(self):
        first, second, third, fourth = self.commits
        self.assertEqual(self.reuse([first], {second, third, fourth}, bumps=["none"]), (False, first))
        self.assertFalse(platforms.version_bump(self.root, self.bump))

    def test_runs_that_cannot_be_listed_plan_the_whole_workspace(self):
        with mock.patch.object(platforms, "green_push_commits", side_effect=RuntimeError("HTTP 502")):
            with mock.patch("sys.stderr"):
                self.assertEqual(
                    platforms.push_reuse("o/r", self.root, self.head, "tests macos", "macos"), (False, "")
                )

    def test_green_push_commits_reads_this_platforms_passed_runs_on_main(self):
        asked = []

        def fetch(args):
            asked.append(args)
            return {"workflow_runs": [{"head_sha": "a"}]}

        self.assertEqual(platforms.green_push_commits("o/r", "windows", fetch), {"a"})
        self.assertIn("repos/o/r/actions/workflows/ci-windows.yml/runs", asked[0])
        for field in ["branch=main", "event=push", "status=success"]:
            self.assertIn(field, asked[0])


if __name__ == "__main__":
    unittest.main()
