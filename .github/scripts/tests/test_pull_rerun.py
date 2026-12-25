import sys
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import pull_rerun as pr

REPO = "o/r"
HEAD = "a" * 40
BRANCH = "shot editor#keys"
NO_RUNNER = [{"message": "The job was not acquired by Runner of type hosted even after multiple attempts"}]
MACOS = "Build for the live test (macos)"


def job(name, conclusion="success", steps=3, runner_id=7):
    return {"id": 5, "name": name, "conclusion": conclusion, "steps": [{}] * steps, "runner_id": runner_id}


def unstarted(name=MACOS):
    return job(name, "cancelled", 0, 0)


class PullRerunTests(unittest.TestCase):
    def rerun(self, jobs, notes=NO_RUNNER, branch_sha=HEAD, attempt=1, **changes):
        run = {
            "event": "pull_request",
            "status": "completed",
            "conclusion": "failure",
            "run_attempt": 1,
            "head_sha": HEAD,
            "head_branch": BRANCH,
            "head_repository": {"full_name": REPO},
            **changes,
        }
        self.calls = []

        def api(args):
            self.calls.append(args)
            path = args[-1]
            if path.endswith("/annotations"):
                return notes
            if "/jobs?" in path:
                return {"jobs": jobs}
            if "/git/matching-refs/" in path:
                longer = {"ref": f"refs/heads/{BRANCH}-2", "object": {"sha": HEAD}}
                own = {"ref": f"refs/heads/{BRANCH}", "object": {"sha": branch_sha}}
                return [own, longer] if branch_sha else [longer]
            return run

        with patch.object(pr, "api", api):
            return pr.rerun(REPO, 9, attempt)

    def posts(self):
        return [call[2] for call in self.calls if call[0] == "--method"]

    def test_reruns_a_run_whose_only_failed_jobs_never_started(self):
        cases = [
            ("live test", [job("Classify the live test"), unstarted()]),
            ("tests, whose gate fails with them", [unstarted("lint + test (macos-26-intel)"), job(pr.GATE_JOB, "failure")]),
        ]
        for name, jobs in cases:
            with self.subTest(name):
                self.assertIn("never started", self.rerun(jobs))
                self.assertEqual(self.posts(), [f"repos/{REPO}/actions/runs/9/rerun-failed-jobs"])
        self.assertIn([f"repos/{REPO}/git/matching-refs/heads/shot%20editor%23keys"], self.calls)

    def test_reruns_a_platform_run_that_ended_cancelled_with_no_gate_of_its_own(self):
        jobs = [job("macos / plan"), unstarted("macos / lint + test")]
        self.assertIn("never started", self.rerun(jobs, conclusion="cancelled"))
        self.assertEqual(self.posts(), [f"repos/{REPO}/actions/runs/9/rerun-failed-jobs"])

    def test_leaves_every_other_run_alone(self):
        cases = [
            ("a build failed too", {"jobs": [unstarted(), job("Build for the live test (linux)", "failure")]}),
            ("cancelled by a newer push", {"jobs": [unstarted()], "notes": [{"message": "Canceling since a higher priority waiting request exists"}]}),
            ("only the gate failed", {"jobs": [job(pr.GATE_JOB, "failure")]}),
            ("the branch moved on", {"jobs": [unstarted()], "branch_sha": "b" * 40}),
            ("the branch was deleted", {"jobs": [unstarted()], "branch_sha": None}),
            ("a fork's branch", {"jobs": [unstarted()], "head_repository": {"full_name": "x/r"}}),
            ("a merge queue run", {"jobs": [unstarted()], "event": "merge_group"}),
            ("a person cancelled a running job", {"jobs": [job("macos / lint + test", "cancelled")], "conclusion": "cancelled"}),
            ("a skipped run", {"jobs": [unstarted()], "conclusion": "skipped"}),
            ("a newer attempt exists", {"jobs": [unstarted()], "run_attempt": 2}),
            ("two reruns were not enough", {"jobs": [unstarted()], "run_attempt": 3, "attempt": 3}),
        ]
        for name, given in cases:
            with self.subTest(name):
                self.assertIn("left alone", self.rerun(**given))
                self.assertEqual(self.posts(), [])

    def test_the_gate_it_skips_is_the_one_a_pull_request_run_has(self):
        workflow = (SCRIPTS.parent / "workflows/ci.yml").read_text()
        self.assertIn(f"&& 'queue gate' || '{pr.GATE_JOB}' }}}}", workflow)


if __name__ == "__main__":
    unittest.main()
