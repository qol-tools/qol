#!/usr/bin/env python3
"""Run one release build for each merge queue batch.

Every queue entry lints and tests its own queue commit, which holds main, the
entries ahead of it and its own change. Only the tail, the last entry GitHub is
building, runs the release build, planned against main so it compiles every
change in the batch. When that build and the tail's own jobs pass, the tail
marks each entry its commit holds as built and passes the merge gate of each
one whose own jobs passed. An entry whose jobs finish later passes its own gate
when it finds the mark, so no entry waits on a runner.

A failed batch release build comes back as one pull request holding the whole
batch, and the originals close. When the tail leaves without a build, the
reconciler, which runs after every queue run, reruns the new tail's batch role
so it builds. Each action first checks that its commit is still a live queue
entry, so a run GitHub rebuilt acts on nothing.

A job GitHub never started, cancelled with no steps, no runner and the "was not
acquired by Runner" annotation, says nothing about the change. When those are
the only failed jobs of an entry's first attempt, the gate posts no verdict, so
the entry stays queued, and the reconciler reruns the run's failed jobs once.
A second attempt fails the gate as any other failure does.
"""

import json
import os
import re
import sys
from functools import partial
import time

import platform_gate
import platforms
from queue_report import comment, errors, failed_jobs
from queue_verdict import gh_json
from unstarted_jobs import failed_and_ran

BATCH_JOB = "batch role"
GATE_JOB = "queue gate"
UNSTARTED_RERUNS = 1
GATE = "merge gate"
CHECKED = "queue entry checks"
BUILT = "batch release build"
BUILDING = {"AWAITING_CHECKS", "MERGEABLE", "LOCKED"}
BATCH_BRANCH = "queue-batch/"
MAX_ATTEMPTS = 3
CONVENTIONAL = re.compile(r"^(?P<type>[a-z]+)(?:\((?P<scope>[^)]*)\))?(?P<breaking>!)?:")
TITLE_LIMIT = 72
QUERY = """
query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    mergeQueue(branch: "main") {
      entries(first: 50) {
        nodes {
          position
          state
          headCommit { oid }
          baseCommit { oid }
          pullRequest { number title headRefName }
        }
      }
    }
  }
}
"""


def queue_entries(data: dict) -> list[dict]:
    queue = data["data"]["repository"]["mergeQueue"]
    nodes = queue["entries"]["nodes"] if queue else []
    return sorted(
        (
            {
                "position": node["position"],
                "state": node["state"],
                "oid": (node.get("headCommit") or {}).get("oid"),
                "base": (node.get("baseCommit") or {}).get("oid"),
                "number": node["pullRequest"]["number"],
                "title": node["pullRequest"]["title"],
                "branch": node["pullRequest"]["headRefName"],
            }
            for node in nodes
        ),
        key=lambda entry: entry["position"],
    )


def own_entry(entries: list[dict], sha: str) -> dict | None:
    return next((entry for entry in entries if entry["oid"] == sha), None)


def role(entries: list[dict], sha: str) -> str:
    own = own_entry(entries, sha)
    if own is None:
        return "gone"
    behind = any(entry["position"] > own["position"] and entry["state"] in BUILDING for entry in entries)
    return "ahead" if behind else "tail"


def batch(entries: list[dict], own: dict) -> list[dict]:
    """The entries own's commit holds, front to back, following each queue commit's parent."""
    by_oid = {entry["oid"]: entry for entry in entries if entry["oid"]}
    held = [own]
    while held[-1]["base"] in by_oid and len(held) <= len(entries):
        held.append(by_oid[held[-1]["base"]])
    return held[::-1]


def numbers(entries: list[dict]) -> str:
    refs = [f"#{entry['number']}" for entry in entries]
    return refs[0] if len(refs) == 1 else f"{', '.join(refs[:-1])} and {refs[-1]}"


def combined_scope(parsed: list[re.Match | None]) -> str | None:
    """Every original's scope, or None when one original names none."""
    tokens: list[str] = []
    for match in parsed:
        if not match or not match["scope"]:
            return None
        for token in match["scope"].split(","):
            token = token.strip().lower()
            if token and token not in tokens:
                tokens.append(token)
    return ",".join(tokens) or None


def combined_title(entries: list[dict]) -> str:
    """Versioning releases on feat, fix and perf, so the title keeps the highest type. A title
    with no scope releases every unit the batch reaches, so it names the originals' scopes."""
    parsed = [CONVENTIONAL.match(entry["title"]) for entry in entries]
    types = [match["type"] for match in parsed if match]
    kind = next((name for name in ("feat", "fix", "perf") if name in types), types[0] if types else "chore")
    breaking = "!" if any(match and match["breaking"] for match in parsed) else ""
    scope = combined_scope(parsed)
    if scope:
        for summary in (f"land {numbers(entries)} together", f"land {len(entries)} pull requests together"):
            title = f"{kind}({scope}){breaking}: {summary}"
            if len(title) <= TITLE_LIMIT:
                return title
    return f"{kind}{breaking}: land {numbers(entries)} together"


def combined_body(entries: list[dict], failure: str) -> str:
    originals = "\n".join(f"* {entry['title']} (#{entry['number']})" for entry in entries)
    return "\n\n".join(
        [
            "The batch release build failed, so these pull requests come back as this one and the "
            "originals are closed. Push the fix here: a pull request GitHub Actions opens starts no "
            "checks until its first push.",
            originals,
            failure,
        ]
    )


def api(args: list[str]) -> dict:
    for attempt in range(MAX_ATTEMPTS):
        try:
            return gh_json(args)
        except RuntimeError:
            if attempt == MAX_ATTEMPTS - 1:
                raise
            time.sleep(5)
    raise AssertionError("unreachable")


def live_entries(repo: str) -> list[dict]:
    owner, name = repo.split("/")
    return queue_entries(api(["graphql", "-f", f"query={QUERY}", "-f", f"owner={owner}", "-f", f"name={name}"]))


def live_entry(repo: str, sha: str) -> dict | None:
    return own_entry(live_entries(repo), sha)


def merged(repo: str, sha: str) -> bool:
    return api([f"repos/{repo}/compare/main...{sha}"])["status"] in ("behind", "identical")


def latest_check(repo: str, sha: str, name: str) -> str | None:
    runs = api(
        [
            "--method",
            "GET",
            f"repos/{repo}/commits/{sha}/check-runs",
            "-f",
            f"check_name={name}",
            "-f",
            "filter=latest",
        ]
    )["check_runs"]
    return runs[0].get("conclusion") if runs else None


def passed(repo: str, sha: str, name: str) -> bool:
    return latest_check(repo, sha, name) == "success"


def post_check(repo: str, sha: str, name: str, conclusion: str, summary: str, url: str) -> None:
    api(
        [
            "--method",
            "POST",
            f"repos/{repo}/check-runs",
            "-f",
            f"name={name}",
            "-f",
            f"head_sha={sha}",
            "-f",
            "status=completed",
            "-f",
            f"conclusion={conclusion}",
            "-f",
            f"details_url={url}",
            "-f",
            f"output[title]={name}",
            "-f",
            f"output[summary]={summary}",
        ]
    )


def decide(repo: str, sha: str, sleep=time.sleep) -> str:
    """A just-enqueued entry can lag the queue listing, so a missing entry is looked up again."""
    for attempt in range(MAX_ATTEMPTS):
        entries = live_entries(repo)
        if own_entry(entries, sha) or attempt == MAX_ATTEMPTS - 1:
            return role(entries, sha)
        sleep(10)
    raise AssertionError("unreachable")


def never_started(repo: str, run_id: str, attempt: int) -> list[str]:
    if attempt > UNSTARTED_RERUNS:
        return []
    jobs = api([f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"])["jobs"]
    judged = [
        job
        for job in jobs
        if job.get("status") == "completed" and job["name"] not in (GATE_JOB, platforms.VERDICT_JOB)
    ]
    failed, ran = failed_and_ran(judged, lambda job: api([f"repos/{repo}/check-runs/{job['id']}/annotations"]))
    return [] if ran else [job["name"] for job in failed]


def never_started_or_none(repo: str, run_id: str, attempt: int) -> list[str]:
    try:
        return never_started(repo, run_id, attempt)
    except (RuntimeError, KeyError, json.JSONDecodeError) as error:
        print(f"::warning::could not tell whether GitHub started every job: {error}", file=sys.stderr)
        return []


def gate(repo: str, sha: str, own_passed: bool, own_role: str, run_url: str, unstarted=lambda: []) -> str:
    entries = live_entries(repo)
    own = own_entry(entries, sha)
    if own is None:
        if merged(repo, sha):
            return "merged: nothing left to gate"
        return "stale: GitHub rebuilt or removed this entry, so this run gates nothing"
    if not own_passed:
        names = unstarted()
        if names:
            return f"#{own['number']} waits for a rerun: GitHub never started {', '.join(names)}"
        post_check(repo, sha, GATE, "failure", "A job of this queue entry failed.", run_url)
        return f"failed the merge gate of #{own['number']}"
    post_check(repo, sha, CHECKED, "success", "Every job of this queue entry passed.", run_url)
    if own_role == "tail":
        held = batch(entries, own)
        summary = f"The batch release build of {numbers(held)} passed."
        for entry in reversed(held):
            post_check(repo, entry["oid"], BUILT, "success", summary, run_url)
        gated = [entry for entry in reversed(held) if entry is own or passed(repo, entry["oid"], CHECKED)]
        for entry in gated:
            post_check(repo, entry["oid"], GATE, "success", summary, run_url)
        return f"built {numbers(held)} and passed the merge gate of {numbers(gated[::-1])}"
    if passed(repo, sha, BUILT):
        post_check(repo, sha, GATE, "success", "A batch release build behind this entry covered it.", run_url)
        return f"#{own['number']} was already built by the batch: passed its merge gate"
    return f"#{own['number']} waits for the batch release build of an entry behind it"


def create_branch(repo: str, branch: str, sha: str) -> None:
    try:
        api(["--method", "POST", f"repos/{repo}/git/refs", "-f", f"ref=refs/heads/{branch}", "-f", f"sha={sha}"])
    except RuntimeError:
        if api([f"repos/{repo}/git/ref/heads/{branch}"])["object"]["sha"] != sha:
            raise


def open_pull(repo: str, branch: str, title: str, body: str) -> int:
    owner = repo.split("/")[0]
    existing = api(["--method", "GET", f"repos/{repo}/pulls", "-f", f"head={owner}:{branch}", "-f", "state=open"])
    if existing:
        return existing[0]["number"]
    created = api(
        [
            "--method",
            "POST",
            f"repos/{repo}/pulls",
            "-f",
            f"title={title}",
            "-f",
            f"head={branch}",
            "-f",
            "base=main",
            "-f",
            f"body={body}",
        ]
    )
    return created["number"]


def failure_report(repo: str, sha: str, run_id: str, run_url: str) -> str:
    own = api([f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100"])["jobs"]
    jobs = failed_jobs(platforms.queue_lane_jobs(repo, sha, api) + own)
    failed = [(job, errors(api([f"repos/{repo}/check-runs/{job['id']}/annotations"]))) for job in jobs]
    return comment(failed, run_url)


def from_another_repository(repo: str, entry: dict) -> bool:
    head = api([f"repos/{repo}/pulls/{entry['number']}"])["head"]
    return (head.get("repo") or {}).get("full_name") != repo


def combine(repo: str, sha: str, run_id: str, run_url: str) -> int | None:
    entries = live_entries(repo)
    own = own_entry(entries, sha)
    if own is None:
        print("stale: GitHub rebuilt or removed this entry, so this run combines nothing")
        return None
    held = [entry for entry in batch(entries, own) if entry is own or not passed(repo, entry["oid"], GATE)]
    if len(held) < 2:
        print(f"#{own['number']} was alone: it goes back on its own")
        return None
    if own["branch"].startswith(BATCH_BRANCH):
        print(f"#{own['number']} already combines a batch: it goes back on its own")
        return None
    foreign = [entry for entry in held if from_another_repository(repo, entry)]
    if foreign:
        print(f"the batch holds {numbers(foreign)} from another repository: nothing is combined")
        return None
    branch = f"{BATCH_BRANCH}{sha[:7]}"
    create_branch(repo, branch, sha)
    number = open_pull(repo, branch, combined_title(held), combined_body(held, failure_report(repo, sha, run_id, run_url)))
    note = "\n".join(
        [
            "> [!NOTE]",
            f"> **Batched into #{number}** · the batch release build of {numbers(held)} failed.",
            f"> Push fixes to #{number}; this pull request stays closed.",
        ]
    )
    for entry in reversed(held):
        try:
            api(["--method", "POST", f"repos/{repo}/issues/{entry['number']}/comments", "-f", f"body={note}"])
            api(["--method", "PATCH", f"repos/{repo}/pulls/{entry['number']}", "-f", "state=closed"])
        except RuntimeError as error:
            print(f"::warning::could not close #{entry['number']}: {error}", file=sys.stderr)
    print(f"combined {numbers(held)} into #{number}")
    return number


def queue_runs(repo: str, sha: str) -> dict[str, dict]:
    return platforms.newest_per_workflow(platforms.head_runs(repo, sha, "merge_group", api))


def reconcile(repo: str, run_url: str) -> str:
    building = [entry for entry in live_entries(repo) if entry["state"] in BUILDING and entry["oid"]]
    notes = []
    rerunning = set()
    for entry in building:
        oid = entry["oid"]
        if passed(repo, oid, BUILT) and passed(repo, oid, CHECKED) and not passed(repo, oid, GATE):
            post_check(repo, oid, GATE, "success", "A batch release build behind this entry covered it.", run_url)
            notes.append(f"passed the merge gate of #{entry['number']}")
        names = rerun_unstarted_or_none(repo, entry)
        if names:
            rerunning.add(oid)
            notes.append(f"reran #{entry['number']}: GitHub never started {', '.join(names)}")
    tails = [entry for entry in building if latest_check(repo, entry["oid"], GATE) != "failure"]
    if not tails:
        return "; ".join(notes + ["no entry is building"])
    tail = tails[-1]
    if tail["oid"] not in rerunning:
        notes.append(f"#{tail['number']} {retail(repo, tail, run_url)}")
    return "; ".join(notes)


def rerun_unstarted_or_none(repo: str, entry: dict) -> list[str]:
    try:
        return rerun_unstarted(repo, entry)
    except (RuntimeError, KeyError, json.JSONDecodeError) as error:
        print(f"::warning::could not rerun #{entry['number']}: {error}", file=sys.stderr)
        return []


def rerun_unstarted(repo: str, entry: dict) -> list[str]:
    if latest_check(repo, entry["oid"], GATE) == "failure":
        return []
    names = []
    for run in queue_runs(repo, entry["oid"]).values():
        if run.get("status") != "completed" or run.get("conclusion") not in ("failure", "cancelled"):
            continue
        unstarted = never_started(repo, str(run["id"]), run.get("run_attempt", 1))
        if unstarted:
            api(["--method", "POST", f"repos/{repo}/actions/runs/{run['id']}/rerun-failed-jobs"])
            names += unstarted
    return names


def rerun_job(repo: str, job: dict) -> None:
    api(["--method", "POST", f"repos/{repo}/actions/jobs/{job['id']}/rerun"])


def retail(repo: str, tail: dict, run_url: str) -> str:
    if passed(repo, tail["oid"], BUILT):
        return "is built"
    runs = queue_runs(repo, tail["oid"])
    core = runs.pop("core", None)
    if core is None or core.get("status") != "completed":
        return "is still running"
    if core.get("run_attempt", 1) >= MAX_ATTEMPTS:
        return f"ran {core['run_attempt']} times: left to the check timeout"
    if not passed(repo, tail["oid"], CHECKED):
        return "did not pass its own jobs"
    lanes = {}
    for platform, run in runs.items():
        jobs = platforms.run_jobs(repo, run["id"], api) if run.get("status") == "completed" else []
        if platform_gate.finished(run, jobs):
            lanes[platform] = jobs
    if not lanes:
        return "is still running"
    states = {platform: platform_gate.release_state(platform, jobs) for platform, jobs in lanes.items()}
    nothing_left = set(states) == set(platforms.PLATFORMS) and set(states.values()) == {platform_gate.NONE}
    if platform_gate.BUILT in states.values() or nothing_left:
        return gate(repo, tail["oid"], True, "tail", run_url)
    if platform_gate.FAILED in states.values():
        return "already ran its release build"
    core_jobs = platforms.run_jobs(repo, core["id"], api)
    role_job = next((job for job in core_jobs if job["name"] == BATCH_JOB), None)
    if role_job is None:
        return "has no batch role job"
    for platform, jobs in lanes.items():
        wanted = platforms.job_name(platform, platforms.BATCH_JOB)
        for job in jobs:
            if job["name"] == wanted and states[platform] == platform_gate.ABSENT:
                rerun_job(repo, job)
    rerun_job(repo, role_job)
    return "is the tail now: reran its batch role to build the batch"


def write_output(name: str, value: str) -> None:
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
        handle.write(f"{name}={value}\n")


def main() -> int:
    command = sys.argv[1] if len(sys.argv) > 1 else ""
    repo = os.environ["GITHUB_REPOSITORY"]
    sha = os.environ.get("GITHUB_SHA", "")
    run_id = os.environ["GITHUB_RUN_ID"]
    run_url = f"{os.environ['GITHUB_SERVER_URL']}/{repo}/actions/runs/{run_id}"
    try:
        if command == "role":
            decided = decide(repo, sha)
        elif command == "gate":
            attempt = int(os.environ.get("GITHUB_RUN_ATTEMPT", "1"))
            own_passed = os.environ["VERDICT"] == "success"
            unstarted = partial(never_started_or_none, repo, run_id, attempt)
            print(gate(repo, sha, own_passed, os.environ.get("ROLE", ""), run_url, unstarted))
            return 0
        elif command == "combine":
            number = combine(repo, sha, run_id, run_url)
            write_output("combined", str(number or ""))
            return 0
        elif command == "reconcile":
            print(reconcile(repo, run_url))
            return 0
        else:
            print(f"usage: {sys.argv[0]} role|gate|combine|reconcile", file=sys.stderr)
            return 2
    except (RuntimeError, KeyError, ValueError, json.JSONDecodeError) as error:
        if command != "role":
            print(f"::error::merge queue batch {command} failed: {error}", file=sys.stderr)
            return 1
        print(f"::warning::building the release here, the queue could not be read: {error}", file=sys.stderr)
        decided = "tail"
    write_output("role", decided)
    print(f"role={decided}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
