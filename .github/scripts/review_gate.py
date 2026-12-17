#!/usr/bin/env python3

import json
import os
import re
import subprocess
import sys
import time
from collections.abc import Callable
from pathlib import Path

sys.path.append(os.path.dirname(os.path.abspath(__file__)))

from cancel_superseded_queue_runs import cancel
from queue_verdict import gh_json

REVIEW_BOT = "github-actions[bot]"
REVIEW_WORKFLOW = "claude-review.yml"
VERDICT_JOB = "claude review"
COMMAND = re.compile(r"/review-override ([0-9a-f]{40})")
OVERRIDE_WORKFLOW_PATH = ".github/workflows/review-override.yml"
OVERRIDE_EVENT = "issue_comment"
OWNER = "KMRH47"
RECORD = re.compile(r"<!-- qol-review-override ([0-9a-f]{40}) (\S+) (\d+) -->")
USAGE_ERRORS = frozenset({"rate_limit", "billing_error"})
TRIGGER = re.compile(r"review override for comment (\d+)")
EDITS_QUERY = "query($ids: [ID!]!) { nodes(ids: $ids) { ... on IssueComment { id lastEditedAt editor { login } includesCreatedEdit } } }"
EDITS_BATCH = 100
CANCEL_GRACE_SECONDS = 300
RESTART_POLLS = 12
POLL_SECONDS = 5


def gh(args: list[str]) -> str:
    result = subprocess.run(["gh", "api", *args], capture_output=True, text=True, check=False)
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip() or f"gh api {args[-1]} failed")
    return result.stdout


def review_runs(repo: str, head_sha: str) -> list[dict]:
    return gh_json(
        [f"repos/{repo}/actions/workflows/{REVIEW_WORKFLOW}/runs?head_sha={head_sha}&event=pull_request&per_page=20"]
    )["workflow_runs"]


def comments(repo: str, pr: str) -> list[dict]:
    pages = json.loads(gh(["--paginate", "--slurp", f"repos/{repo}/issues/{pr}/comments"]))
    found = [comment for page in pages for comment in page]
    owned = [comment["node_id"] for comment in found if (comment.get("user") or {}).get("login") == OWNER and comment.get("node_id")]
    edits = {}
    for start in range(0, len(owned), EDITS_BATCH):
        ids = [field for node_id in owned[start : start + EDITS_BATCH] for field in ("-f", f"ids[]={node_id}")]
        for node in gh_json(["graphql", "-f", f"query={EDITS_QUERY}", *ids])["data"]["nodes"]:
            if node:
                edits[node["id"]] = {key: node[key] for key in ("lastEditedAt", "editor", "includesCreatedEdit")}
    return [{**comment, **edits.get(comment.get("node_id"), {})} for comment in found]


def run_of(repo: str, run_id: str) -> dict:
    return gh_json([f"repos/{repo}/actions/runs/{run_id}"])


def is_owner_override_run(run: dict) -> bool:
    if run.get("path") != OVERRIDE_WORKFLOW_PATH or run.get("event") != OVERRIDE_EVENT:
        return False
    return (run.get("triggering_actor") or {}).get("login") == OWNER


def never_edited(comment: dict) -> bool:
    return comment.get("lastEditedAt", "missing") is None and comment.get("editor", "missing") is None and comment.get("includesCreatedEdit", True) is False


def asked_by_owner(earlier: list[dict], head_sha: str) -> set[str]:
    asked = set()
    for comment in earlier:
        if (comment.get("user") or {}).get("login") != OWNER or not never_edited(comment):
            continue
        named = COMMAND.fullmatch(((comment.get("body") or "").strip().splitlines() or [""])[0].strip())
        if named and named.group(1) == head_sha:
            asked.add(str(comment.get("id")))
    return asked


def triggered_by(run: dict, asked: set[str]) -> bool:
    named = TRIGGER.fullmatch(run.get("display_title") or "")
    return bool(named) and named.group(1) in asked


def override_for(entries: list[dict], head_sha: str, repo: str, lookup: Callable[[str, str], dict] | None = None) -> dict | None:
    lookup = lookup or run_of
    for index in range(len(entries) - 1, -1, -1):
        comment = entries[index]
        match = RECORD.match(comment.get("body") or "")
        if (comment.get("user") or {}).get("login") != REVIEW_BOT or not match or match.group(1) != head_sha:
            continue
        asked = asked_by_owner(entries[:index], head_sha)
        if not asked:
            continue
        try:
            run = lookup(repo, match.group(3))
        except RuntimeError:
            continue
        if is_owner_override_run(run) and triggered_by(run, asked):
            return {"actor": match.group(2), "url": comment.get("html_url", "")}
    return None


def record(head_sha: str, actor: str, run_id: str) -> str:
    return "\n".join(
        [
            f"<!-- qol-review-override {head_sha} {actor} {run_id} -->",
            "",
            "> [!NOTE]",
            f"> **Review override** · @{actor} passed the review of `{head_sha[:7]}`.",
            "> The claude review check passes for this commit only; a new push is reviewed again.",
            "",
        ]
    )


def verdict(env: dict, summary: str | None) -> int:
    event, review = env.get("EVENT", ""), env.get("VERDICT", "")
    print(f"event: {event}, bot: {env.get('BOT', '')}, verdict: {review or 'none'}")
    if event == "merge_group" or env.get("BOT") == "true":
        return 0
    reviewed, base = env["BASE"], gh_json([f"repos/{env['GITHUB_REPOSITORY']}/pulls/{env['PR_NUMBER']}"])["base"]["ref"]
    if base != reviewed:
        print(
            f"::error::{env['HEAD_SHA'][:7]} was reviewed against {reviewed}, and the base is now {base}. "
            f"Close and reopen the pull request, or push a commit, to review it against {base}."
        )
        return 1
    if review == "pass":
        return 0
    override = override_for(comments(env["GITHUB_REPOSITORY"], env["PR_NUMBER"]), env["HEAD_SHA"], env["GITHUB_REPOSITORY"])
    if not override:
        if review == "quota":
            print(
                "::error::the review did not run because review usage ran out. "
                "Rerun the whole claude review run once usage resets; only a pass verdict or an owner override may queue"
            )
        else:
            print(f"::error::the review verdict is {review or 'missing'}; only a pass verdict or an owner override may queue")
        return 1
    note = f"@{override['actor']} overrode the {review or 'missing'} review verdict of {env['HEAD_SHA'][:7]}: {override['url']}"
    print(f"::notice title=Review override::{note}")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(f"### Review override\n\n{note}\n")
    return 0


def usage_exhausted(stream: str) -> bool:
    errors = []
    for line in stream.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(event, dict) and event.get("type") == "assistant" and not event.get("parent_tool_use_id"):
            errors.append(event.get("error"))
    return bool(errors) and errors[-1] in USAGE_ERRORS


def end_if_superseded(repo: str, head_sha: str, run_id: str, sleep: Callable[[float], None] = time.sleep) -> int:
    newer = [run for run in review_runs(repo, head_sha) if run["id"] > int(run_id)]
    if not newer:
        print("no newer review run of this commit, so the verdict decides")
        return 0
    print(f"review run {newer[0]['html_url']} replaced this one, so this run ends cancelled")
    cancel(repo, run_id)
    sleep(CANCEL_GRACE_SECONDS)
    print("::error::this run was not cancelled")
    return 1


def rerun_verdict(repo: str, review: dict, sleep: Callable[[float], None]) -> None:
    jobs = gh_json([f"repos/{repo}/actions/runs/{review['id']}/jobs?per_page=100"])["jobs"]
    job = next((job for job in jobs if job["name"] == VERDICT_JOB), None)
    if job is None:
        raise RuntimeError(f"no {VERDICT_JOB} job in {review['html_url']}")
    gh(["--method", "POST", f"repos/{repo}/actions/jobs/{job['id']}/rerun"])
    print(f"reran the verdict: {review['html_url']}")
    for _ in range(RESTART_POLLS):
        if gh_json([f"repos/{repo}/actions/runs/{review['id']}"]).get("status") != "completed":
            return
        sleep(POLL_SECONDS)


def refuse(repo: str, pr: str, reason: str) -> int:
    gh(["--method", "POST", f"repos/{repo}/issues/{pr}/comments", "-f", f"body=> [!WARNING]\n> **Review override refused** · {reason}\n"])
    print(f"::error::{reason}")
    return 1


def apply_override(repo: str, pr: str, body: str, actor: str, run_id: str, sleep: Callable[[float], None] = time.sleep) -> int:
    named = COMMAND.fullmatch((body.strip().splitlines() or [""])[0].strip())
    if not named:
        return refuse(repo, pr, "name the full 40-character head commit the override is for: `/review-override <sha>`.")
    head_sha = gh_json([f"repos/{repo}/pulls/{pr}"])["head"]["sha"]
    if head_sha != named.group(1):
        return refuse(repo, pr, f"`{named.group(1)[:7]}` is not the head commit `{head_sha[:7]}`, so its review was not overridden.")
    review = max(review_runs(repo, head_sha), key=lambda run: run["id"], default=None)
    if review is None or review.get("status") != "completed":
        return refuse(repo, pr, f"the review of `{head_sha[:7]}` has not finished, so there is no verdict to override yet.")
    if review.get("conclusion") == "success":
        print(f"the review of {head_sha[:7]} already passed: {review['html_url']}")
        return 0
    if not override_for(comments(repo, pr), head_sha, repo):
        gh(["--method", "POST", f"repos/{repo}/issues/{pr}/comments", "-f", f"body={record(head_sha, actor, run_id)}"])
    print(f"@{actor} overrode the review of {head_sha[:7]}: {review['html_url']}")
    rerun_verdict(repo, review, sleep)
    return 0


def main(argv: list[str]) -> int:
    env = os.environ
    command = argv[1] if len(argv) > 1 else ""
    try:
        if command == "verdict":
            return verdict(env, env.get("GITHUB_STEP_SUMMARY"))
        if command == "superseded":
            return end_if_superseded(env["GITHUB_REPOSITORY"], env["HEAD_SHA"], env["GITHUB_RUN_ID"])
        if command == "usage":
            path = argv[2] if len(argv) > 2 else ""
            if not path:
                print("usage: review_gate.py usage <stream.jsonl>", file=sys.stderr)
                return 2
            return 0 if usage_exhausted(Path(path).read_text(encoding="utf-8", errors="replace")) else 1
        if command == "override":
            return apply_override(env["GITHUB_REPOSITORY"], env["PR_NUMBER"], env["COMMENT"], env["ACTOR"], env["GITHUB_RUN_ID"])
    except (RuntimeError, KeyError, OSError, json.JSONDecodeError) as error:
        print(f"::error::{error}")
        return 1
    print("usage: review_gate.py verdict|superseded|override|usage", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
