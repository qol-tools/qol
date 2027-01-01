#!/usr/bin/env python3

import json
import os
import sys
from urllib.parse import quote

from platforms import VERDICT_JOB
from queue_batch import api
from unstarted_jobs import failed_and_ran

GATE_JOB = "merge gate"
MAX_RERUNS = 2


def refusal(repo: str, run: dict, attempt: int) -> str | None:
    if run.get("event") != "pull_request":
        return f"a {run.get('event')} run is not a pull request run"
    if (run.get("head_repository") or {}).get("full_name") != repo:
        return "the branch lives in another repository"
    if run.get("status") != "completed" or run.get("conclusion") not in ("failure", "cancelled"):
        return f"the run ended {run.get('conclusion')}, not failure"
    if run.get("run_attempt") != attempt:
        return f"attempt {attempt} is not the run's latest, {run.get('run_attempt')}"
    if attempt > MAX_RERUNS:
        return f"the run was rerun {attempt - 1} times already"
    return None


def rerun(repo: str, run_id: int, attempt: int) -> str:
    run = api([f"repos/{repo}/actions/runs/{run_id}"])
    refused = refusal(repo, run, attempt)
    if refused:
        return f"left alone: {refused}"
    jobs = api([f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"])["jobs"]
    judged = [job for job in jobs if job["name"] not in (GATE_JOB, VERDICT_JOB)]
    failed, ran = failed_and_ran(judged, lambda job: api([f"repos/{repo}/check-runs/{job['id']}/annotations"]))
    if ran:
        return f"left alone: {', '.join(job['name'] for job in ran)} ran and failed"
    if not failed:
        return "left alone: no job failed"
    branch = run["head_branch"]
    refs = api([f"repos/{repo}/git/matching-refs/heads/{quote(branch, safe='/')}"])
    if {"ref": f"refs/heads/{branch}", "sha": run["head_sha"]} not in [
        {"ref": ref["ref"], "sha": ref["object"]["sha"]} for ref in refs
    ]:
        return "left alone: the branch is gone or has a newer push, whose run a rerun would cancel"
    api(["--method", "POST", f"repos/{repo}/actions/runs/{run_id}/rerun-failed-jobs"])
    return f"reran: GitHub never started {', '.join(job['name'] for job in failed)}"


def main() -> int:
    try:
        print(rerun(os.environ["GITHUB_REPOSITORY"], int(os.environ["RUN_ID"]), int(os.environ["RUN_ATTEMPT"])))
    except (RuntimeError, KeyError, ValueError, json.JSONDecodeError) as error:
        print(f"::error::could not rerun the jobs GitHub never started: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
