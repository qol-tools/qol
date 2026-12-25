#!/usr/bin/env python3

import json
import os
import sys
from pathlib import Path

import queue_batch
from platforms import write_outputs

MAIN = "refs/heads/main"
SHARED_BRANCHES = ("gh-readonly-queue/", queue_batch.BATCH_BRANCH)
BOT_BRANCHES = "dependabot/"


def own_head(repo: str, head: dict) -> bool:
    ref = str(head.get("ref") or "")
    return (head.get("repo") or {}).get("full_name") == repo and bool(ref) and not ref.startswith(SHARED_BRANCHES)


def own_pull(repo: str, pull: dict) -> bool:
    head = pull["head"]
    if not own_head(repo, head) or head["ref"].startswith(BOT_BRANCHES):
        return False
    return (pull.get("user") or {}).get("type") == "User"


def own_merge_group(repo: str, sha: str) -> bool:
    entries = queue_batch.live_entries(repo)
    own = queue_batch.own_entry(entries, sha)
    if own is None:
        return False
    held = queue_batch.batch(entries, own)
    if not held[0]["base"] or not queue_batch.merged(repo, held[0]["base"]):
        return False
    return all(own_head(repo, queue_batch.api([f"repos/{repo}/pulls/{entry['number']}"])["head"]) for entry in held)


def decide(event: str, payload: dict, repo: str, sha: str, ref: str) -> bool:
    if event == "pull_request":
        return own_pull(repo, payload["pull_request"])
    if event == "merge_group":
        return own_merge_group(repo, sha)
    if event in ("push", "workflow_dispatch"):
        return ref == MAIN
    if event == "workflow_run":
        run = payload["workflow_run"]
        return (
            run.get("event") == "push"
            and run.get("head_branch") == "main"
            and (run.get("head_repository") or {}).get("full_name") == repo
        )
    return False


def decide_or_refuse(event: str, event_path: str, repo: str, sha: str, ref: str) -> bool:
    try:
        payload = json.loads(Path(event_path).read_text(encoding="utf-8"))
        return decide(event, payload, repo, sha, ref)
    except (OSError, RuntimeError, KeyError, TypeError, ValueError, AttributeError, IndexError) as error:
        print(f"::warning::using GitHub's machine, this run could not be judged: {error}", file=sys.stderr)
        return False


def main() -> int:
    write_outputs(
        {
            "own_machine": decide_or_refuse(
                os.environ.get("GITHUB_EVENT_NAME", ""),
                os.environ.get("GITHUB_EVENT_PATH", ""),
                os.environ.get("GITHUB_REPOSITORY", ""),
                os.environ.get("GITHUB_SHA", ""),
                os.environ.get("GITHUB_REF", ""),
            )
        }
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
