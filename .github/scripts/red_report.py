#!/usr/bin/env python3

import json
import os
import sys

import platform_gate
import platforms
from queue_verdict import gh_json
from release_candidate import (
    fail_attestations,
    main_holds_only_version_bumps_after,
    parse_release_tags,
    validate_repo,
    validate_sha,
)

AUTHOR = "github-actions[bot]"


def title(platform: str) -> str:
    return f"{platform} is red on main"


def release_title(platform: str) -> str:
    return f"{platform} release is red on main"


def open_issue(repo: str, name: str) -> int | None:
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
        (issue["number"] for issue in issues if issue["title"] == name and "pull_request" not in issue),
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


def file_report(repo: str, name: str, body: str, again: str) -> str:
    number = open_issue(repo, name)
    if number:
        comment(repo, number, again)
        return f"commented on #{number}"
    created = gh_json(["--method", "POST", f"repos/{repo}/issues", "-f", f"title={name}", "-f", f"body={body}"])
    return f"opened #{created['number']}"


def release_report(repo: str, sha: str, platform: str, tags: str, run_url: str) -> str:
    unreleased = fail_attestations(repo, sha, parse_release_tags(tags), platform, run_url)
    where = f"`{sha[:7]}` ([run]({run_url}))"
    left = ", ".join(unreleased) or "every tag is attested, so a step after the attestation failed"
    body = (
        f"The {platform} release lane failed at {where}: {left}. {platform} users stay on their previous "
        "version and the other platforms release as usual. Close this once a later lane released it."
    )
    return file_report(repo, release_title(platform), body, f"Failed again at {where}: {left}.")


def report(repo: str, sha: str, platform: str, results: dict[str, str], reused: bool, run_url: str) -> str:
    where = f"`{sha[:7]}` ([run]({run_url}))"
    if "failure" in results.values():
        body = (
            f"The {platform} jobs failed on main at {where}. The other platforms go on merging; "
            f"this closes itself when {platform} passes on main again."
        )
        return file_report(repo, title(platform), body, f"Still red at {where}.")
    tested = results.get("check") == "success" or (reused and queue_tested(repo, sha, platform))
    if not tested:
        return "nothing tested this platform: the report stays as it is"
    number = open_issue(repo, title(platform))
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
    try:
        if sys.argv[1:] == ["release"]:
            sha = validate_sha(env["CANDIDATE_SHA"])
            print(release_report(validate_repo(repo), sha, env["LANE_OS"], env["RELEASE_TAGS"], run_url))
            return 0
        results = {"plan": env["PLAN_RESULT"], "check": env["CHECK_RESULT"], "registry": env["REGISTRY_RESULT"]}
        print(report(repo, env["GITHUB_SHA"], env["PLATFORM"], results, env.get("REUSED") == "true", run_url))
    except (RuntimeError, KeyError, ValueError, json.JSONDecodeError) as error:
        print(f"::error::could not report the state of main: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
