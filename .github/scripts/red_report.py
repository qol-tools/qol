#!/usr/bin/env python3

import json
import os
import sys

import platform_gate
import platforms
from queue_verdict import gh_json
from release_candidate import main_holds_only_version_bumps_after

AUTHOR = "github-actions[bot]"


def title(platform: str) -> str:
    return f"{platform} is red on main"


def open_issue(repo: str, platform: str) -> int | None:
    issues = gh_json(
        [
            "--method",
            "GET",
            f"repos/{repo}/issues",
            "-f",
            "state=open",
            "-f",
            f"creator={AUTHOR}",
            "-f",
            "per_page=100",
        ]
    )
    return next(
        (issue["number"] for issue in issues if issue["title"] == title(platform) and "pull_request" not in issue),
        None,
    )


def queue_tested(repo: str, sha: str, platform: str) -> bool:
    run = platforms.newest_per_workflow(platforms.head_runs(repo, sha, "merge_group", gh_json)).get(platform)
    if not run:
        return False
    jobs = platforms.run_jobs(repo, run["id"], gh_json)
    return platform_gate.check_state(platform, run, jobs) == platform_gate.GREEN


def comment(repo: str, number: int, body: str) -> None:
    gh_json(["--method", "POST", f"repos/{repo}/issues/{number}/comments", "-f", f"body={body}"])


def report(repo: str, sha: str, platform: str, results: dict[str, str], reused: bool, run_url: str) -> str:
    where = f"`{sha[:7]}` ([run]({run_url}))"
    if "failure" in results.values():
        number = open_issue(repo, platform)
        if number:
            comment(repo, number, f"Still red at {where}.")
            return f"commented on #{number}"
        body = (
            f"The {platform} jobs failed on main at {where}. The other platforms go on merging; "
            f"this closes itself when {platform} passes on main again."
        )
        created = gh_json(
            ["--method", "POST", f"repos/{repo}/issues", "-f", f"title={title(platform)}", "-f", f"body={body}"]
        )
        return f"opened #{created['number']}"
    tested = results.get("check") == "success" or (reused and queue_tested(repo, sha, platform))
    if not tested:
        return "nothing tested this platform: the report stays as it is"
    number = open_issue(repo, platform)
    if number is None:
        return "green, and no report is open"
    if not main_holds_only_version_bumps_after(repo, sha):
        return f"green, but main moved on: #{number} stays for a newer run to close"
    comment(repo, number, f"Green again at {where}.")
    gh_json(["--method", "PATCH", f"repos/{repo}/issues/{number}", "-f", "state=closed"])
    return f"closed #{number}"


def main() -> int:
    env = os.environ
    repo = env["GITHUB_REPOSITORY"]
    run_url = f"{env['GITHUB_SERVER_URL']}/{repo}/actions/runs/{env['GITHUB_RUN_ID']}"
    results = {"plan": env["PLAN_RESULT"], "check": env["CHECK_RESULT"], "registry": env["REGISTRY_RESULT"]}
    try:
        print(report(repo, env["GITHUB_SHA"], env["PLATFORM"], results, env.get("REUSED") == "true", run_url))
    except (RuntimeError, KeyError, ValueError, json.JSONDecodeError) as error:
        print(f"::error::could not report the state of main: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
