import sys
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import platform_gate as gate  # noqa: E402
import platforms  # noqa: E402

NOW = datetime(2026, 12, 1, 12, 0, tzinfo=timezone.utc)
GREEN, RED, NONE, PENDING = gate.GREEN, gate.RED, gate.NONE, gate.PENDING
BUILT, FAILED, ABSENT = gate.BUILT, gate.FAILED, gate.ABSENT


def job(platform: str, name: str, conclusion: str | None, **steps: str) -> dict:
    named = {
        "work": platforms.WORK_STEP,
        "trusted": platforms.TRUSTED_STEP,
        "nothing": platforms.NO_RELEASE_STEP,
    }
    return {
        "name": f"{platform} / {name}",
        "conclusion": conclusion,
        "steps": [{"name": named[key], "conclusion": value} for key, value in steps.items()],
    }


def tested(platform: str = "linux", check: str = "success", work: str = "success", trusted: str = "skipped") -> list[dict]:
    return [job(platform, "plan", "success", work=work, trusted=trusted), job(platform, "lint + test", check)]


class CheckStateTests(unittest.TestCase):
    def test_is_green_only_when_the_platform_was_tested(self):
        cases = [
            ("passed", tested(), GREEN),
            ("trusted from the pull request", tested(check="skipped", trusted="success"), GREEN),
            ("no work", tested(check="skipped", work="skipped"), NONE),
            ("skipped with work", tested(check="skipped"), RED),
            ("failed", tested(check="failure"), RED),
            ("timed out", tested(check="timed_out"), RED),
            ("cancelled", tested(check="cancelled"), RED),
            ("no jobs", [], RED),
            ("no plan", tested()[1:], RED),
            ("the plan failed", [job("linux", "plan", "failure", work="success")], RED),
            ("a plan that never said whether it has work", [job("linux", "plan", "success")], RED),
            ("the registry tool failed", [*tested(), job("linux", "registry tool build", "failure")], RED),
            ("another platform's jobs", tested("macos"), RED),
        ]
        for name, jobs, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(gate.check_state("linux", {}, jobs), expected)

    def test_reporting_jobs_do_not_turn_a_platform_red(self):
        jobs = [*tested(), job("linux", "Cancel superseded queue runs", "failure"), job("linux", "release build", "failure")]
        self.assertEqual(gate.check_state("linux", {}, jobs), GREEN)


class ReleaseStateTests(unittest.TestCase):
    def test_reads_the_release_build_of_the_batch(self):
        def release(conclusion: str) -> list[dict]:
            return [job("linux", "batch", "success", nothing="skipped"), job("linux", "release build", conclusion)]

        cases = [
            ("built", release("success"), BUILT),
            ("broke", release("failure"), FAILED),
            ("timed out", release("timed_out"), FAILED),
            ("cancelled", release("cancelled"), ABSENT),
            ("not the tail", release("skipped"), ABSENT),
            ("nothing to release", [job("linux", "batch", "success", nothing="success")], gate.NONE),
            ("the batch job broke", [job("linux", "batch", "failure")], ABSENT),
            ("no jobs", [], ABSENT),
        ]
        for name, jobs, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(gate.release_state("linux", jobs), expected)


class LaneTests(unittest.TestCase):
    def run_record(self, status: str = "completed", conclusion: str = "success") -> dict:
        return {"status": status, "conclusion": conclusion}

    def test_a_run_that_has_not_finished_is_pending(self):
        for run in [None, self.run_record("queued", None), self.run_record("in_progress", None)]:
            with self.subTest(run=run):
                self.assertEqual(gate.lane("linux", run, []), (PENDING, PENDING))

    def test_a_cancelled_run_is_not_finished_whatever_its_jobs_say(self):
        cancelled = self.run_record(conclusion="cancelled")
        cases = [
            ("cancelled mid test", cancelled, tested(check="cancelled")),
            ("cancelled before any job", cancelled, []),
            ("cancelled beside a failed job", cancelled, tested(check="failure")),
            ("passed checks, cancelled release build", cancelled, [*tested(), job("linux", "release build", "cancelled")]),
            ("only cancelled jobs in a failed run", self.run_record(conclusion="failure"), tested(check="cancelled")),
        ]
        for name, run, jobs in cases:
            with self.subTest(name=name):
                self.assertEqual(gate.lane("linux", run, jobs), (PENDING, PENDING))

    def test_a_failed_run_is_judged_at_once(self):
        jobs = [*tested(check="failure"), job("linux", "release build", "cancelled")]
        self.assertEqual(gate.lane("linux", self.run_record(conclusion="failure"), jobs), (RED, ABSENT))

    def test_a_platform_that_stays_cancelled_never_passes_the_gate(self):
        lanes = {name: (PENDING, PENDING) for name in platforms.PLATFORMS}
        for tail in [False, True]:
            with self.subTest(tail=tail):
                self.assertEqual(gate.judge(lanes, tail), {"verdict": gate.WAIT})


class JudgeTests(unittest.TestCase):
    def judge(self, lanes: list[tuple[str, str]], tail: bool = False) -> tuple[str, bool, bool]:
        verdict = gate.judge(dict(zip(platforms.PLATFORMS, lanes)), tail)
        return verdict["verdict"], verdict.get("built", False), verdict.get("release_failed", False)

    def test_the_first_green_platform_passes_an_entry_that_is_not_the_tail(self):
        cases = [
            ([(GREEN, ABSENT), (PENDING, PENDING), (PENDING, PENDING)], gate.PASS),
            ([(RED, ABSENT), (RED, ABSENT), (GREEN, ABSENT)], gate.PASS),
            ([(PENDING, PENDING), (RED, ABSENT), (RED, ABSENT)], gate.WAIT),
            ([(RED, ABSENT), (NONE, NONE), (PENDING, PENDING)], gate.WAIT),
            ([(RED, ABSENT), (RED, ABSENT), (RED, ABSENT)], gate.FAIL),
            ([(RED, ABSENT), (NONE, NONE), (NONE, NONE)], gate.FAIL),
            ([(NONE, NONE), (NONE, NONE), (NONE, NONE)], gate.PASS),
            ([(PENDING, PENDING), (NONE, NONE), (NONE, NONE)], gate.WAIT),
        ]
        for lanes, expected in cases:
            with self.subTest(lanes=lanes):
                self.assertEqual(self.judge(lanes)[0], expected)

    def test_the_tail_also_needs_the_first_release_build(self):
        cases = [
            ([(GREEN, BUILT), (PENDING, PENDING), (PENDING, PENDING)], (gate.PASS, True, False)),
            ([(GREEN, ABSENT), (PENDING, PENDING), (NONE, NONE)], (gate.WAIT, False, False)),
            ([(GREEN, FAILED), (GREEN, BUILT), (NONE, NONE)], (gate.PASS, True, False)),
            ([(GREEN, FAILED), (PENDING, PENDING), (NONE, NONE)], (gate.WAIT, False, False)),
            ([(GREEN, FAILED), (RED, FAILED), (NONE, NONE)], (gate.FAIL, False, True)),
            ([(GREEN, NONE), (PENDING, PENDING), (PENDING, PENDING)], (gate.PASS, True, False)),
            ([(NONE, NONE), (NONE, NONE), (NONE, NONE)], (gate.PASS, True, False)),
            ([(GREEN, ABSENT), (RED, ABSENT), (NONE, NONE)], (gate.PASS, False, False)),
            ([(RED, FAILED), (RED, FAILED), (RED, FAILED)], (gate.FAIL, False, False)),
        ]
        for lanes, expected in cases:
            with self.subTest(lanes=lanes):
                self.assertEqual(self.judge(lanes, tail=True), expected)


class SiblingTests(unittest.TestCase):
    def test_ignores_runs_from_before_this_one_and_of_other_pull_requests(self):
        def run(run_id: int, platform: str, minutes: int, pulls: list[int]) -> dict:
            return {
                "id": run_id,
                "path": f".github/workflows/ci-{platform}.yml",
                "created_at": (NOW + timedelta(minutes=minutes)).isoformat(),
                "pull_requests": [{"number": number} for number in pulls],
            }

        runs = [run(1, "linux", -30, [7]), run(2, "macos", 0, [8]), run(3, "windows", 0, [])]
        self.assertEqual(sorted(gate.siblings(runs, NOW - gate.EARLIEST_SIBLING, 7)), ["windows"])
        self.assertEqual(sorted(gate.siblings(runs, NOW - gate.EARLIEST_SIBLING, None)), ["macos", "windows"])


class PollTests(unittest.TestCase):
    def poll(self, lanes: list, ticks: int = 100) -> dict:
        answers = iter(lanes)
        clock = iter(range(0, ticks * 10_000, 100))

        def observe(*_args):
            found = next(answers, lanes[-1])
            if isinstance(found, Exception):
                raise found
            return dict(zip(platforms.PLATFORMS, found))

        with mock.patch.object(gate, "observe", observe):
            with mock.patch("sys.stderr"), mock.patch("sys.stdout"):
                return gate.poll("o/r", "s", "pull_request", NOW, None, False,
                                 sleep=lambda _: None, clock=lambda: next(clock))

    waiting = [(PENDING, PENDING)] * 3

    def test_returns_the_first_verdict(self):
        self.assertEqual(self.poll([self.waiting, [(GREEN, ABSENT), *self.waiting[1:]]])["verdict"], gate.PASS)

    def test_fails_when_no_platform_answers_in_time(self):
        self.assertEqual(self.poll([self.waiting])["verdict"], gate.FAIL)

    def test_fails_when_the_runs_cannot_be_read(self):
        self.assertEqual(self.poll([RuntimeError("HTTP 500")])["verdict"], gate.FAIL)

    def test_a_single_read_error_is_waited_out(self):
        green = [(GREEN, ABSENT), *self.waiting[1:]]
        self.assertEqual(self.poll([RuntimeError("HTTP 500"), green])["verdict"], gate.PASS)


if __name__ == "__main__":
    unittest.main()
