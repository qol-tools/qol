import importlib.util
import sys
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
_SPEC = importlib.util.spec_from_file_location("queue_report", SCRIPTS / "queue_report.py")
qr = importlib.util.module_from_spec(_SPEC)
sys.modules["queue_report"] = qr
_SPEC.loader.exec_module(qr)

SHA = "b28d8825b" + "0" * 31
RUN_URL = "https://github.com/o/r/actions/runs/9"


def job(name: str, conclusion: str | None) -> dict:
    return {"name": name, "conclusion": conclusion, "html_url": f"https://job/{name}"}


class FailedJobsTests(unittest.TestCase):
    def test_keeps_failed_and_timed_out_jobs_only(self):
        jobs = [
            job("ubuntu", "failure"),
            job("macos", "success"),
            job("windows", "skipped"),
            job("slow", "timed_out"),
            job("report", None),
        ]
        self.assertEqual([j["name"] for j in qr.failed_jobs(jobs)], ["ubuntu", "slow"])


def note(message: str, path: str = ".github", line: int | None = None, level: str = "failure") -> dict:
    return {"message": message, "path": path, "start_line": line, "annotation_level": level}


class ErrorsTests(unittest.TestCase):
    def test_keeps_failures_with_their_place_and_drops_exit_codes(self):
        lines = qr.errors(
            [
                note("This edit makes a test race\n a short clock", "libs/a.rs", 12),
                note("plan failed"),
                note("Process completed with exit code 1."),
                note("deprecated", level="warning"),
            ]
        )
        self.assertEqual(lines, ["- `libs/a.rs:12` This edit makes a test race a short clock", "- plan failed"])


class CommentTests(unittest.TestCase):
    def test_is_a_caution_alert_naming_each_failed_job_and_its_errors(self):
        body = qr.comment([(job("Plan affected crates", "failure"), ["- boom"]), (job("gate", "failure"), [])], RUN_URL)
        self.assertEqual(
            body,
            "> [!CAUTION]\n"
            "> **Merge queue failed** · [Plan affected crates](https://job/Plan affected crates), [gate](https://job/gate)\n"
            "> Queueing this head again fails the same way unless the failure was flaky. Push a fix first.\n\n"
            "#### Plan affected crates\n\n- boom\n\n"
            f"<sub>merge queue · [queue run]({RUN_URL})</sub>",
        )

    def test_caps_the_errors_per_job(self):
        body = qr.comment([(job("lint", "failure"), [f"- e{i}" for i in range(12)])], RUN_URL)
        self.assertIn("- e9\n- 2 more in [the log](https://job/lint)", body)
        self.assertNotIn("- e10", body)


class EntryFailuresTests(unittest.TestCase):
    def failures(self, own: list[dict], lane: list[dict], sha: str = SHA) -> list[str]:
        def gh(args):
            if args[-1] == "per_page=100" and "repos/o/r/actions/runs" in args:
                return {"workflow_runs": [{"id": 56, "path": ".github/workflows/ci-macos.yml"}]}
            if args[0].startswith("repos/o/r/actions/runs/56/jobs"):
                return {"jobs": lane}
            return {"jobs": own}

        with mock.patch.object(qr, "gh_json", gh):
            return [found["name"] for found in qr.entry_failures("o/r", sha, "9")]

    def test_names_the_failed_job_of_a_platform_run_instead_of_the_verdict_that_waited_for_it(self):
        own = [job("platform verdict", "failure"), job("checks", "success")]
        self.assertEqual(self.failures(own, [job("macos / lint + test", "failure")]), ["macos / lint + test"])

    def test_keeps_the_verdict_when_it_is_the_only_failure(self):
        own = [job("platform verdict", "failure")]
        self.assertEqual(self.failures(own, [job("macos / lint + test", "success")]), ["platform verdict"])

    def test_reads_only_its_own_run_without_a_commit(self):
        own = [job("checks", "failure")]
        self.assertEqual(self.failures(own, [job("macos / lint + test", "failure")], sha=""), ["checks"])


class ReportTests(unittest.TestCase):
    def test_fails_the_pull_request_head_then_comments(self):
        calls = []

        def gh(args):
            calls.append(args)
            if args[0].endswith("/jobs?per_page=100"):
                return {"jobs": [dict(job("ubuntu", "failure"), id=7)]}
            if args[0].endswith("/annotations"):
                return [note("boom", "a.rs", 3)]
            if args[0] == "repos/o/r/pulls/40":
                return {"head": {"sha": SHA}}
            return {}

        with mock.patch.object(qr, "gh_json", gh):
            result = qr.report("o/r", f"refs/heads/gh-readonly-queue/main/pr-40-{SHA}", "9", RUN_URL)
        self.assertEqual(result, f"failed {SHA[:7]} and commented on #40")
        self.assertEqual(calls[1], ["repos/o/r/check-runs/7/annotations"])
        self.assertEqual(calls[4][:3], ["--method", "POST", "repos/o/r/issues/40/comments"])
        self.assertIn("`a.rs:3` boom", calls[4][4])
        self.assertEqual(
            calls[3],
            [
                "--method", "POST", f"repos/o/r/statuses/{SHA}",
                "-f", "state=failure", "-f", "context=merge queue",
                "-f", "description=Sent back: ubuntu", "-f", f"target_url={RUN_URL}",
            ],
        )

    def test_other_branches_post_nothing(self):
        with mock.patch.object(qr, "gh_json", side_effect=AssertionError("no api call")):
            self.assertEqual(qr.report("o/r", "refs/heads/main", "9", RUN_URL), "no pull request in refs/heads/main")

    def test_a_run_github_rebuilt_or_an_inherited_failure_posts_nothing(self):
        ref = f"refs/heads/gh-readonly-queue/main/pr-40-{SHA}"
        cases = [
            (("gone", None), "#40 has a newer queue commit: this run reports nothing"),
            (("inherited", {"number": 39}), "#40 inherits the failure of #39 ahead of it: GitHub rebuilds it once that leaves"),
        ]
        for cause, expected in cases:
            with self.subTest(cause=cause[0]), mock.patch.object(qr, "gh_json", side_effect=AssertionError("no api call")):
                self.assertEqual(qr.report("o/r", ref, "9", RUN_URL, cause), expected)

    def test_names_the_entry_ahead_that_still_runs(self):
        calls = []

        def gh(args):
            calls.append(args)
            if args[0].endswith("/jobs?per_page=100"):
                return {"jobs": [dict(job("ubuntu", "failure"), id=7)]}
            if args[0] == "repos/o/r/pulls/40":
                return {"head": {"sha": SHA}}
            return []

        ref = f"refs/heads/gh-readonly-queue/main/pr-40-{SHA}"
        with mock.patch.object(qr, "gh_json", gh):
            qr.report("o/r", ref, "9", RUN_URL, ("pending", {"number": 39}))
        self.assertIn("description=Sent back: ubuntu while #39 ahead still runs", calls[3])


if __name__ == "__main__":
    unittest.main()
