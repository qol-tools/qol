#!/usr/bin/env python3

import json
import os
import sys
import time
from pathlib import Path

import plugin_version
import queue_verdict
from queue_verdict import gh_json

PLATFORMS = ("linux", "macos", "windows")
CORE_WORKFLOW = ".github/workflows/ci.yml"
WORKFLOWS = {platform: f".github/workflows/ci-{platform}.yml" for platform in PLATFORMS}
PLAN_PREFIXES = {"linux": "ubuntu", "macos": "macos", "windows": "windows"}
PLAN_JOB = "plan"
CHECK_JOB = "lint + test"
REGISTRY_JOB = "registry tool build"
BATCH_JOB = "batch"
RELEASE_JOB = "release build"
CORE_CHECKS_JOB = "checks"
WORK_STEP = "This platform has work"
TRUSTED_STEP = "Pull request results cover this entry"
REUSED_STEP = "The merge queue already tested this commit"
NO_RELEASE_STEP = "This platform has nothing to release"
VERDICT_JOB = "platform verdict"
PICKED = ("clippy", "build", "test", "doctest", "skip")
QUEUE_POLL_SECONDS = 60
QUEUE_DEADLINE_SECONDS = 190 * 60
HISTORY_LIMIT = 500


def job_name(platform: str, job: str) -> str:
    return f"{platform} / {job}"


def run_path(run: dict) -> str:
    return str(run.get("path") or "").split("@", 1)[0]


def head_runs(repo: str, sha: str, event: str, fetch=None) -> list[dict]:
    return (fetch or gh_json)(
        [
            "--method",
            "GET",
            f"repos/{repo}/actions/runs",
            "-f",
            f"head_sha={sha}",
            "-f",
            f"event={event}",
            "-f",
            "per_page=100",
        ]
    )["workflow_runs"]


def newest_per_workflow(runs: list[dict]) -> dict[str, dict]:
    keys = {CORE_WORKFLOW: "core", **{path: platform for platform, path in WORKFLOWS.items()}}
    newest: dict[str, dict] = {}
    for run in sorted(runs, key=lambda run: run["id"]):
        key = keys.get(run_path(run))
        if key:
            newest[key] = run
    return newest


def run_jobs(repo: str, run_id: int, fetch=None) -> list[dict]:
    return (fetch or gh_json)([f"repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"])["jobs"]


def queue_lane_jobs(repo: str, sha: str, fetch=None) -> list[dict]:
    runs = newest_per_workflow(head_runs(repo, sha, "merge_group", fetch))
    return [job for key, run in runs.items() if key in PLATFORMS for job in run_jobs(repo, run["id"], fetch)]


def pick(platform: str, plan: dict) -> dict:
    prefix = PLAN_PREFIXES[platform]
    picked = {name: plan.get(f"{prefix}_{name}", "") for name in PICKED}
    linux = platform == "linux"
    picked["tray_dev"] = plan.get("tray_dev", False) if linux else False
    picked["registry_tool_skip"] = plan.get("registry_tool_skip", False) if linux else True
    picked["has_work"] = picked["skip"] is not True
    return picked


def rendered(value: object) -> str:
    return json.dumps(value) if isinstance(value, bool) else str(value)


def write_outputs(values: dict) -> None:
    text = "".join(f"{key}={rendered(value)}\n" for key, value in values.items())
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
        handle.write(text)
    sys.stdout.write(text)


def queue_run_open(repo: str, sha: str, workflow: str) -> bool:
    return any(
        run.get("name") == workflow and run.get("status") != "completed"
        for run in head_runs(repo, sha, "merge_group")
    )


def reused_queue_run(repo: str, sha: str, workflow: str, sleep=time.sleep, clock=time.monotonic) -> bool:
    deadline = clock() + QUEUE_DEADLINE_SECONDS
    try:
        while queue_run_open(repo, sha, workflow) and clock() < deadline:
            sleep(QUEUE_POLL_SECONDS)
        return queue_verdict.landed_verdict(repo, sha, workflow)
    except (RuntimeError, KeyError, json.JSONDecodeError) as error:
        print(f"::warning::running the full workflow: {error}", file=sys.stderr)
        return False


def green_push_commits(repo: str, platform: str, fetch=None) -> set[str]:
    workflow = Path(WORKFLOWS[platform]).name
    runs = (fetch or gh_json)(
        [
            "--method",
            "GET",
            f"repos/{repo}/actions/workflows/{workflow}/runs",
            "-f",
            "branch=main",
            "-f",
            "event=push",
            "-f",
            "status=success",
            "-f",
            "per_page=100",
        ]
    )["workflow_runs"]
    return {run["head_sha"] for run in runs}


def since_last_green(root: Path, sha: str, green: set[str]) -> tuple[str, list[str]]:
    history = plugin_version.run_git(
        ["log", "--first-parent", f"--max-count={HISTORY_LIMIT}", "--format=%H%x09%s", sha], root
    )
    since = [sha]
    for line in history.splitlines()[1:]:
        commit, subject = line.split("\t", 1)
        if commit in green and subject != plugin_version.VERSION_BUMP_SUBJECT:
            return commit, since
        since.append(commit)
    return "", since


def version_bump(root: Path, sha: str) -> bool:
    try:
        plugin_version.verified_version_bump_parent(root, sha)
    except (RuntimeError, ValueError):
        return False
    return True


def push_reuse(repo: str, root: Path, sha: str, workflow: str, platform: str) -> tuple[bool, str]:
    try:
        base, since = since_last_green(root, sha, green_push_commits(repo, platform))
        if not base or not reused_queue_run(repo, sha, workflow):
            return False, base
        for commit in since[1:]:
            if not version_bump(root, commit) and not queue_verdict.landed_verdict(repo, commit, workflow):
                print(f"{commit} has no passed merge queue run of {workflow}", file=sys.stderr)
                return False, base
        return True, base
    except (RuntimeError, KeyError, ValueError, json.JSONDecodeError) as error:
        print(f"::warning::running the full workspace: {error}", file=sys.stderr)
        return False, ""


def main() -> int:
    command = sys.argv[1:]
    if command == ["reuse"]:
        env = os.environ
        reused, base = push_reuse(
            env["GITHUB_REPOSITORY"], Path.cwd(), env["GITHUB_SHA"], env["GITHUB_WORKFLOW"], env["PLATFORM"]
        )
        write_outputs({"reused": reused, "base": base})
        return 0
    if len(command) != 2 or command[0] != "pick" or command[1] not in PLATFORMS:
        print(f"usage: {sys.argv[0]} reuse | pick {'|'.join(PLATFORMS)}", file=sys.stderr)
        return 2
    plan = json.loads(Path(os.environ["QOL_AFFECTED_OUTPUT"]).read_text())
    write_outputs(pick(command[1], plan))
    return 0


if __name__ == "__main__":
    sys.exit(main())
