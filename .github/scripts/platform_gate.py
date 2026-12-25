#!/usr/bin/env python3

import json
import os
import sys
import time
from datetime import datetime, timedelta

import platforms
from queue_trust import pull_head
from queue_verdict import gh_json, queued_pull

GREEN = "green"
RED = "red"
NONE = "none"
PENDING = "pending"
BUILT = "built"
FAILED = "failed"
ABSENT = "absent"
PASS = "success"
FAIL = "failure"
WAIT = "wait"
BROKEN = {"failure", "timed_out", "cancelled", "action_required", "startup_failure", "stale"}
BUILD_BROKE = {"failure", "timed_out"}
EARLIEST_SIBLING = timedelta(minutes=5)
POLL_SECONDS = 60
DEADLINE_SECONDS = 200 * 60
MAX_ERRORS = 10
READ_ERRORS = (RuntimeError, KeyError, TypeError, ValueError, AttributeError)


def moment(value: str) -> datetime:
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def of_pull(run: dict, pull: int | None) -> bool:
    return pull is None or not run.get("pull_requests") or pull in [item["number"] for item in run["pull_requests"]]


def siblings(runs: list[dict], not_before: datetime, pull: int | None) -> dict[str, dict]:
    matching = [run for run in runs if moment(run["created_at"]) >= not_before and of_pull(run, pull)]
    return platforms.newest_per_workflow(matching)


def by_name(jobs: list[dict]) -> dict[str, dict]:
    return {job["name"]: job for job in jobs}


def steps_of(job: dict | None) -> dict[str, str]:
    return {step.get("name"): step.get("conclusion") for step in (job or {}).get("steps") or []}


def finished(run: dict | None, jobs: list[dict]) -> bool:
    if run is None or run.get("status") != "completed" or run.get("conclusion") == "cancelled":
        return False
    broken = [job.get("conclusion") for job in jobs if job.get("conclusion") in BROKEN]
    return not broken or any(conclusion != "cancelled" for conclusion in broken)


def check_state(platform: str, run: dict, jobs: list[dict]) -> str:
    named = by_name(jobs)
    tested = (platforms.PLAN_JOB, platforms.CHECK_JOB, platforms.REGISTRY_JOB, platforms.BATCH_JOB)
    if any(named.get(platforms.job_name(platform, job), {}).get("conclusion") in BROKEN for job in tested):
        return RED
    plan = named.get(platforms.job_name(platform, platforms.PLAN_JOB))
    steps = steps_of(plan)
    if not plan or plan.get("conclusion") != "success" or platforms.WORK_STEP not in steps:
        return RED
    if steps[platforms.WORK_STEP] != "success":
        return NONE
    if steps.get(platforms.TRUSTED_STEP) == "success":
        return GREEN
    check = named.get(platforms.job_name(platform, platforms.CHECK_JOB))
    return GREEN if check and check.get("conclusion") == "success" else RED


def release_state(platform: str, jobs: list[dict]) -> str:
    named = by_name(jobs)
    batch = named.get(platforms.job_name(platform, platforms.BATCH_JOB))
    release = named.get(platforms.job_name(platform, platforms.RELEASE_JOB))
    if steps_of(batch).get(platforms.NO_RELEASE_STEP) == "success":
        return NONE
    conclusion = (release or {}).get("conclusion")
    if conclusion in BUILD_BROKE:
        return FAILED
    return BUILT if conclusion == "success" else ABSENT


def lane(platform: str, run: dict | None, jobs: list[dict]) -> tuple[str, str]:
    if not finished(run, jobs):
        return PENDING, PENDING
    return check_state(platform, run, jobs), release_state(platform, jobs)


def passed_verdict(built: bool) -> dict:
    return {"verdict": PASS, "built": built, "release_failed": False}


def failed_verdict(release_failed: bool = False) -> dict:
    return {"verdict": FAIL, "built": False, "release_failed": release_failed}


def judge(lanes: dict[str, tuple[str, str]], tail: bool) -> dict:
    checks = [check for check, _ in lanes.values()]
    releases = [release for _, release in lanes.values()]
    if RED in checks:
        return failed_verdict()
    if FAILED in releases:
        return failed_verdict(release_failed=True)
    if GREEN not in checks and PENDING in checks:
        return {"verdict": WAIT}
    if not tail:
        return passed_verdict(BUILT in releases)
    finished_green = any(check == GREEN and release == NONE for check, release in lanes.values())
    if BUILT in releases or finished_green or all(release == NONE for release in releases):
        return passed_verdict(True)
    if PENDING in releases:
        return {"verdict": WAIT}
    return passed_verdict(False)


def finished_jobs(repo: str, run: dict | None, seen: dict) -> list[dict]:
    if not run or run.get("status") != "completed":
        return []
    key = (run["id"], run.get("run_attempt"), run.get("updated_at"))
    if key not in seen:
        seen[key] = platforms.run_jobs(repo, run["id"])
    return seen[key]


def unknown(subject: str, error: Exception) -> None:
    print(f"::warning::{subject} could not be read and does not count as failed: {error}", file=sys.stderr)


def red_in_pull_request(repo: str, number: int, seen: dict) -> dict[str, dict]:
    try:
        head = pull_head(repo, number)
        runs = platforms.head_runs(repo, head, "pull_request")
        newest = platforms.newest_per_workflow([run for run in runs if of_pull(run, number)])
    except READ_ERRORS as error:
        unknown(f"the pull request runs of #{number}", error)
        return {}
    red = {}
    for platform in platforms.PLATFORMS:
        run = newest.get(platform)
        try:
            jobs = finished_jobs(repo, run, seen)
            if finished(run, jobs) and check_state(platform, run, jobs) == RED:
                red[platform] = run
        except READ_ERRORS as error:
            unknown(f"the {platform} pull request run of #{number}", error)
    return red


def observe(repo: str, sha: str, event: str, not_before: datetime, pull: int | None, seen: dict,
            queued: int | None = None) -> dict:
    runs = siblings(platforms.head_runs(repo, sha, event), not_before, pull)
    lanes = {}
    for platform in platforms.PLATFORMS:
        run = runs.get(platform)
        lanes[platform] = lane(platform, run, finished_jobs(repo, run, seen))
    if queued is None:
        return lanes
    for platform, run in red_in_pull_request(repo, queued, seen).items():
        print(f"::error::{platform} failed in the run of #{queued} itself: {run.get('html_url')}", flush=True)
        lanes[platform] = (RED, lanes[platform][1])
    return lanes


def poll(repo: str, sha: str, event: str, not_before: datetime, pull: int | None, tail: bool,
         queued: int | None = None, sleep=time.sleep, clock=time.monotonic) -> dict:
    deadline = clock() + DEADLINE_SECONDS
    seen: dict = {}
    errors = 0
    shown = None
    while True:
        try:
            lanes = observe(repo, sha, event, not_before, pull, seen, queued)
            errors = 0
        except (RuntimeError, KeyError, TypeError, ValueError) as error:
            errors += 1
            print(f"::warning::could not read the platform runs: {error}", file=sys.stderr)
            if errors >= MAX_ERRORS:
                return failed_verdict()
            lanes = None
        if lanes is not None:
            line = ", ".join(f"{name}: checks {check}, release {release}" for name, (check, release) in lanes.items())
            if line != shown:
                print(line, flush=True)
                shown = line
            decided = judge(lanes, tail)
            if decided["verdict"] != WAIT:
                return decided
        if clock() >= deadline:
            print("::error::no platform reached a verdict in time", file=sys.stderr)
            return failed_verdict()
        sleep(POLL_SECONDS)


def main() -> int:
    repo = os.environ["GITHUB_REPOSITORY"]
    own = gh_json([f"repos/{repo}/actions/runs/{os.environ['GITHUB_RUN_ID']}"])
    pull = os.environ.get("PR_NUMBER") or None
    head_ref = os.environ.get("HEAD_REF") or ""
    queued = queued_pull(head_ref)
    if head_ref and queued is None:
        print(f"::warning::{head_ref} names no pull request, so none of its own runs is read", file=sys.stderr)
    decided = poll(
        repo,
        os.environ["HEAD_SHA"],
        os.environ["GITHUB_EVENT_NAME"],
        moment(own["created_at"]) - EARLIEST_SIBLING,
        int(pull) if pull else None,
        os.environ.get("ROLE") == "tail",
        queued,
    )
    platforms.write_outputs(decided)
    if decided["verdict"] != PASS:
        print("::error::a platform failed, or none reached a verdict", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
