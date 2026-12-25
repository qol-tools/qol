import sys
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import red_report  # noqa: E402

SHA = "a" * 40
RUN_URL = "https://github.com/o/r/actions/runs/9"
PASSED = {"plan": "success", "check": "success", "registry": "skipped"}


class ReportTests(unittest.TestCase):
    def report(self, results: dict, issues=(), unmoved=True, reused=False, queued=False) -> tuple[str, list[list[str]]]:
        writes = []

        def gh(args):
            if "POST" in args or "PATCH" in args:
                writes.append(args)
                return {"number": 5}
            return list(issues)

        with mock.patch.object(red_report, "gh_json", gh):
            with mock.patch.object(red_report, "main_holds_only_version_bumps_after", return_value=unmoved):
                with mock.patch.object(red_report, "queue_tested", return_value=queued):
                    return red_report.report("o/r", SHA, "macos", results, reused, RUN_URL), writes

    open_report = ({"number": 4, "title": "macos is red on main"},)

    def test_a_failed_job_opens_one_issue_and_then_comments_on_it(self):
        for job in ["plan", "check", "registry"]:
            with self.subTest(job=job):
                message, writes = self.report({**PASSED, job: "failure"})
                self.assertEqual(message, "opened #5")
                self.assertIn("title=macos is red on main", writes[0])
        message, writes = self.report({**PASSED, "check": "failure"}, issues=self.open_report)
        self.assertEqual(message, "commented on #4")
        self.assertEqual(len(writes), 1)

    def test_another_platforms_report_is_left_alone(self):
        message, _ = self.report(PASSED, issues=({"number": 3, "title": "linux is red on main"},))
        self.assertEqual(message, "green, and no report is open")

    def test_only_a_tested_and_current_main_closes_the_report(self):
        skipped = {**PASSED, "check": "skipped"}
        cases = [
            ("passed", PASSED, {}, "closed #4"),
            ("the queue tested it", skipped, {"reused": True, "queued": True}, "closed #4"),
            ("nothing tested it", skipped, {}, "nothing tested"),
            ("a reused run that never tested it", skipped, {"reused": True}, "nothing tested"),
            ("a cancelled check", {**PASSED, "check": "cancelled"}, {}, "nothing tested"),
            ("main moved on", PASSED, {"unmoved": False}, "stays for a newer run"),
        ]
        for name, results, changes, expected in cases:
            with self.subTest(name=name):
                message, writes = self.report(results, issues=self.open_report, **changes)
                self.assertIn(expected, message)
                self.assertEqual(any("state=closed" in call for call in writes), expected == "closed #4")


class MainTests(unittest.TestCase):
    def test_a_report_that_cannot_be_written_fails_the_job(self):
        environment = {
            "GITHUB_REPOSITORY": "o/r",
            "GITHUB_SERVER_URL": "https://github.com",
            "GITHUB_RUN_ID": "9",
            "GITHUB_SHA": SHA,
            "PLATFORM": "linux",
            "PLAN_RESULT": "failure",
            "CHECK_RESULT": "skipped",
            "REGISTRY_RESULT": "skipped",
        }
        with mock.patch.dict("os.environ", environment):
            with mock.patch.object(red_report, "gh_json", side_effect=RuntimeError("HTTP 403")):
                with mock.patch("sys.stderr"):
                    self.assertEqual(red_report.main(), 1)


if __name__ == "__main__":
    unittest.main()
