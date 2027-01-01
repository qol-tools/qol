#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import tomllib
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

import linux_compat
import platforms
import plugin_matrix
import plugin_version
from unstarted_jobs import failed_and_ran

TAG_RE = re.compile(
    r"^(?P<unit>[a-z0-9][a-z0-9-]*)-v"
    r"(?P<version>[0-9]+\.[0-9]+\.[0-9]+)$"
)
REPO_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
SHA_RE = re.compile(r"^[0-9a-f]{40}$")
PACKAGE_RE = re.compile(r"^[A-Za-z0-9_-]+$")
TARGET_RE = re.compile(r"^[A-Za-z0-9_.-]+$")
ATTESTATION_PREFIX = plugin_version.ATTESTATION_PREFIX
HOST_ID = "qol-tray"
CANDIDATE_WORKFLOW_PATH = ".github/workflows/plugin-version.yml"
CANDIDATE_EVENTS = {"workflow_run", "workflow_dispatch"}
LANE_WORKFLOW_PATH = plugin_version.LANE_WORKFLOW_PATH
LANE_EVENTS = {"workflow_dispatch"}
ATTEST_JOB = "Attest and tag"
DISPATCH_JOB = "Dispatch release lanes"
SOURCE_POLL_SECONDS = 60
SOURCE_WAIT_SECONDS = 230 * 60
TARGET_PLATFORMS = {
    row[1]: platform for platform, rows in plugin_matrix.RUNNERS.items() for row in rows
}
ATTESTATION_CREATOR = "github-actions[bot]"
CLI_PACKAGE = "qol"
HOST_BUILD_KINDS = ("qol-tray-linux", "qol-tray-macos", "qol-tray-windows")
SOURCE_WORKFLOWS = (platforms.CORE_WORKFLOW, *platforms.WORKFLOWS.values())
BATCH_BUILD_CHECK = "batch release build"
TAG_JOB = "Attest, tag, and dispatch"
MAX_RERUNS = 2
GPUI_FONT_LICENSE = "libs/gpui/assets/fonts/OFL.txt"
UPLOAD_SLOTS = 32
LINUX_TARGET = "x86_64-unknown-linux-gnu"


@dataclass(frozen=True)
class ReleaseTag:
    value: str
    unit_id: str
    version: str


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat()


def parse_release_tags(value: str) -> list[ReleaseTag]:
    values = value.split()
    if not values:
        raise ValueError("at least one release tag is required")
    if len(values) != len(set(values)):
        raise ValueError("release tags must be unique")

    tags = []
    for raw in values:
        match = TAG_RE.fullmatch(raw)
        if not match:
            raise ValueError(f"invalid release tag: {raw!r}")
        tags.append(
            ReleaseTag(
                value=raw,
                unit_id=match.group("unit"),
                version=match.group("version"),
            )
        )
    return tags


def package_version(path: Path) -> str:
    return str(tomllib.loads(path.read_text())["package"]["version"])


def candidate_plan(root: Path, tags: list[ReleaseTag], platform: str | None = None) -> dict:
    plugin_entries = []
    host_tags = []
    planned = []
    for tag in tags:
        if tag.unit_id == HOST_ID:
            host_tags.append(tag)
            planned.append(tag.value)
            continue
        outputs = plugin_matrix.release_outputs(root, tag.unit_id, tag.version)
        matrix = [
            entry
            for entry in json.loads(outputs["matrix"])["include"]
            if platform is None or TARGET_PLATFORMS[entry["target"]] == platform
        ]
        if matrix:
            planned.append(tag.value)
        plugin_entries.extend(
            {
                **entry,
                "package": outputs["package"],
                "bin_name": outputs["bin_name"],
                "tag": tag.value,
            }
            for entry in matrix
        )

    if len(host_tags) > 1:
        raise ValueError("only one qol-tray candidate is allowed")
    if host_tags:
        actual = package_version(root / "apps/tray/Cargo.toml")
        expected = host_tags[0].version
        if actual != expected:
            raise ValueError(
                f"tag expects version {expected}, got cargo={actual}"
            )

    host_tag = host_tags[0].value if host_tags else ""
    host_kinds = [
        kind for kind in HOST_BUILD_KINDS
        if host_tags and (platform is None or kind == f"{HOST_ID}-{platform}")
    ]
    return {
        "tags": planned,
        "plugin_matrix": {"include": plugin_matrix.group_by_target(plugin_entries)},
        "has_plugins": bool(plugin_entries),
        "has_qol_tray": bool(host_tags),
        "qol_tray_tag": host_tag,
        "host_kinds": host_kinds,
    }


def plan_lanes(plan: dict) -> list[str]:
    lanes = {TARGET_PLATFORMS[row["target"]] for row in plan["plugin_matrix"]["include"]}
    lanes.update(kind.removeprefix(f"{HOST_ID}-") for kind in plan["host_kinds"])
    return sorted(lanes)


def declared_platforms(root: Path, tag: ReleaseTag) -> list[str]:
    if tag.unit_id == HOST_ID:
        return list(platforms.PLATFORMS)
    outputs = plugin_matrix.release_outputs(root, tag.unit_id, tag.version)
    return sorted({TARGET_PLATFORMS[entry["target"]] for entry in json.loads(outputs["matrix"])["include"]})


def planned_builds(plan: dict) -> set[tuple[str, str | None, str | None]]:
    builds = {
        ("plugin", plugin["package"], row["target"])
        for row in plan["plugin_matrix"]["include"]
        for plugin in row["plugins"]
    }
    builds.update((kind, None, None) for kind in plan["host_kinds"])
    return builds


def passed_reports(reports_dir: Path, name: str = "*.json") -> list[dict]:
    reports = [json.loads(path.read_text()) for path in sorted(reports_dir.rglob(name))]
    return [
        report
        for report in reports
        if report.get("name") == "release-build" and report.get("status") == "pass"
    ]


def passed_builds(reports_dir: Path) -> set[tuple[str, str | None, str | None]]:
    return {
        (report["inputs"]["kind"], report["inputs"].get("package"), report["inputs"].get("target"))
        for report in passed_reports(reports_dir)
    }


def build_machine(reports_dir: Path, name: str) -> str:
    machines = {report["inputs"].get("machine", "unknown") for report in passed_reports(reports_dir, name)}
    if len(machines) != 1:
        found = ", ".join(sorted(machines)) or "no passing build report"
        raise RuntimeError(f"cannot tell which kind of machine built {name}: {found}")
    return machines.pop()


def require_build_machine(reports_dir: Path, name: str, attesting: str) -> str:
    built = build_machine(reports_dir, name)
    if built != attesting:
        raise RuntimeError(
            f"{name} was built on a {built} machine, so a {attesting} machine does not attest it"
        )
    return built


def require_candidate_builds(plan: dict, reports_dir: Path) -> None:
    missing = planned_builds(plan) - passed_builds(reports_dir)
    if missing:
        names = sorted(
            "/".join(part for part in build if part) for build in missing
        )
        raise RuntimeError(
            f"no passing candidate build for: {', '.join(names)}"
        )


def plugin_release_files(root: Path, tag: ReleaseTag, platform: str | None = None) -> list[str]:
    outputs = plugin_matrix.release_outputs(root, tag.unit_id, tag.version)
    return [
        f"{entry['artifact_name']}{entry['ext']}"
        for entry in json.loads(outputs["matrix"])["include"]
        if platform is None or TARGET_PLATFORMS[entry["target"]] == platform
    ]


def require_release_files(
    root: Path, tag: ReleaseTag, files_dir: Path, platform: str | None = None
) -> list[str]:
    expected = plugin_release_files(root, tag, platform)
    missing = [name for name in expected if not (files_dir / name).is_file()]
    if missing:
        raise RuntimeError(
            f"{tag.value} is missing candidate files: {', '.join(missing)}"
        )
    return expected


def attestation_context(tag: ReleaseTag, platform: str | None = None) -> str:
    context = f"{ATTESTATION_PREFIX}/{tag.value}"
    if platform:
        context = f"{context}/{platform}"
    if len(context) > 100:
        raise ValueError(f"release tag is too long for an attestation: {tag.value}")
    return context


def validate_repo(repo: str) -> str:
    if not REPO_RE.fullmatch(repo):
        raise ValueError(f"invalid GitHub repository: {repo!r}")
    return repo


def validate_sha(sha: str) -> str:
    value = sha.lower()
    if not SHA_RE.fullmatch(value):
        raise ValueError(f"invalid commit SHA: {sha!r}")
    return value


def successful_ci_run(runs: list[dict], sha: str) -> dict:
    matches = [
        run
        for run in runs
        if run.get("head_sha") == sha and run.get("conclusion") == "success"
    ]
    if not matches:
        raise RuntimeError(f"CI has not succeeded for {sha}")
    return max(matches, key=lambda run: run.get("run_started_at", ""))


def succeeded(run: dict | None, sha: str) -> bool:
    return (run or {}).get("head_sha") == sha and run.get("conclusion") == "success"


def green_platforms(runs: dict[str, dict], sha: str) -> list[str]:
    return [platform for platform in platforms.PLATFORMS if succeeded(runs.get(platform), sha)]


def require_green_runs(runs: dict[str, dict], sha: str) -> None:
    missing = [] if succeeded(runs.get("core"), sha) else [platforms.CORE_WORKFLOW]
    if not green_platforms(runs, sha):
        missing.append("every platform")
    if missing:
        raise RuntimeError(f"CI has not succeeded for {sha} in: {', '.join(missing)}")


def job_facts(jobs: list[dict], platform: str) -> tuple[dict | None, bool, dict[str, str]]:
    named = {job.get("name"): job for job in jobs}
    plan = named.get(platforms.job_name(platform, platforms.PLAN_JOB)) or {}
    check = named.get(platforms.job_name(platform, platforms.CHECK_JOB)) or {}
    steps = {step.get("name"): step.get("conclusion") for step in plan.get("steps") or []}
    planned = plan.get("conclusion") == "success" and platforms.WORK_STEP in steps
    return (plan if planned else None), check.get("conclusion") == "success", steps


def tested_or_without_work(jobs: list[dict], platform: str) -> bool:
    plan, checked, steps = job_facts(jobs, platform)
    if checked:
        return True
    if plan is None:
        return False
    return steps[platforms.WORK_STEP] != "success" or steps.get(platforms.TRUSTED_STEP) == "success"


def reused_queue_verdict(jobs: list[dict], platform: str) -> bool:
    plan, checked, steps = job_facts(jobs, platform)
    return plan is not None and not checked and steps.get(platforms.REUSED_STEP) == "success"


def latest_attestation(
    tag: ReleaseTag, statuses: list[dict], platform: str | None = None
) -> dict | None:
    context = attestation_context(tag, platform)
    matches = [status for status in statuses if status.get("context") == context]
    if not matches:
        return None
    return max(matches, key=lambda status: status.get("created_at", ""))


def attested(tag: ReleaseTag, statuses: list[dict], platform: str) -> bool:
    status = latest_attestation(tag, statuses, platform) or {}
    creator = (status.get("creator") or {}).get("login")
    return status.get("state") == "success" and creator == ATTESTATION_CREATOR


def require_attestation(
    tag: ReleaseTag, statuses: list[dict], repo: str, platform: str | None = None
) -> dict:
    status = latest_attestation(tag, statuses, platform)
    wanted = f"release-candidate attestation for {platform}" if platform else "release-candidate attestation"
    if status is None:
        raise RuntimeError(f"{tag.value} has no {wanted}")
    if status.get("state") != "success":
        raise RuntimeError(f"{tag.value} {wanted} is {status.get('state')}")
    target_url = str(status.get("target_url") or "")
    if attestation_run_id(target_url, repo) is None:
        raise RuntimeError(
            f"{tag.value} attestation does not point to a trusted workflow run"
        )
    creator = (status.get("creator") or {}).get("login")
    if creator != ATTESTATION_CREATOR:
        raise RuntimeError(
            f"{tag.value} attestation was posted by {creator!r}, not {ATTESTATION_CREATOR}"
        )
    return status


def main_run_checks(
    run: dict, run_id: int, repo: str, path: str, events: set[str]
) -> dict[str, bool]:
    return {
        "id": run.get("id") == run_id,
        "path": platforms.run_path(run) == path,
        "event": run.get("event") in events,
        "head_branch": run.get("head_branch") == "main",
        "repository": (run.get("repository") or {}).get("full_name") == repo,
        "head_repository": (run.get("head_repository") or {}).get("full_name") == repo,
    }


def require_checks(run_id: int, kind: str, checks: dict[str, bool]) -> None:
    failed = [name for name, passed in checks.items() if not passed]
    if failed:
        raise RuntimeError(f"attested run {run_id} is not {kind} on main: " + ", ".join(failed))


def require_candidate_run(run: dict, run_id: int, repo: str) -> None:
    checks = main_run_checks(run, run_id, repo, CANDIDATE_WORKFLOW_PATH, CANDIDATE_EVENTS)
    require_checks(run_id, "a Versioning run", checks)


def lane_title(platform: str, sha: str) -> str:
    return f"Release lane {platform} {sha}"


def require_lane_run(run: dict, run_id: int, repo: str, platform: str, sha: str) -> None:
    checks = main_run_checks(run, run_id, repo, LANE_WORKFLOW_PATH, LANE_EVENTS)
    checks["display_title"] = run.get("display_title") == lane_title(platform, sha)
    require_checks(run_id, f"the {platform} release lane of {sha}", checks)


def require_attest_job(jobs: list[dict], run_id: int) -> None:
    if not any(job.get("name") == ATTEST_JOB and job.get("conclusion") == "success" for job in jobs):
        raise RuntimeError(f"run {run_id} has no successful {ATTEST_JOB!r} job")


def attestation_run_id(target_url: str, repo: str) -> int | None:
    pattern = re.compile(
        rf"^https://github\.com/{re.escape(repo)}/actions/runs/([0-9]+)(?:/.*)?$"
    )
    match = pattern.fullmatch(target_url)
    return int(match.group(1)) if match else None


def plugin_release_features(root: Path, package: str) -> list[str]:
    for manifest in sorted(root.glob("plugins/*/plugin.toml")):
        cargo = tomllib.loads((manifest.parent / "Cargo.toml").read_text())
        if cargo["package"]["name"] != package:
            continue
        return tomllib.loads(manifest.read_text()).get("build", {}).get("features", [])
    return []


# A build of its own, so the tray never compiles with features only qol asks for.
def cli_build(target: str) -> list[str]:
    return [
        "cargo", "build", "--release", "--locked", "-p", CLI_PACKAGE, "--bin", CLI_PACKAGE,
        "--target", target,
    ]


def build_commands(
    root: Path, kind: str, package: str | None, target: str | None
) -> list[list[str]]:
    verify = [
        "cargo",
        "run",
        "--quiet",
        "--locked",
        "-p",
        "qol-build-identity",
        "--bin",
        "qol-build-identity",
        "--",
        "verify",
        "production",
    ]
    if kind == "qol-tray-linux":
        return [
            ["cargo", "deb", "-p", "qol-tray", "--locked", "--target", LINUX_TARGET],
            cli_build(LINUX_TARGET),
            verify,
            [sys.executable, ".github/scripts/linux_compat.py", "--package", "qol-tray", "--target", LINUX_TARGET],
            [sys.executable, ".github/scripts/linux_compat.py", "--package", CLI_PACKAGE, "--target", LINUX_TARGET],
        ]
    if kind == "qol-tray-macos":
        return [
            [
                "cargo",
                "build",
                "--release",
                "--locked",
                "--target",
                "aarch64-apple-darwin",
                "--bin",
                "qol-tray",
            ],
            [
                "cargo",
                "build",
                "--release",
                "--locked",
                "--target",
                "x86_64-apple-darwin",
                "--bin",
                "qol-tray",
            ],
            cli_build("aarch64-apple-darwin"),
            cli_build("x86_64-apple-darwin"),
            verify,
        ]
    if kind == "qol-tray-windows":
        return [
            [
                "cargo",
                "build",
                "--release",
                "--locked",
                "--target",
                "x86_64-pc-windows-msvc",
                "--bin",
                "qol-tray",
                "--bin",
                "qol-tray-install",
            ],
            cli_build("x86_64-pc-windows-msvc"),
            verify,
        ]
    if kind != "plugin":
        raise ValueError(f"unknown release build kind: {kind}")
    if package is None or not PACKAGE_RE.fullmatch(package):
        raise ValueError(f"invalid package: {package!r}")
    if target is None or not TARGET_RE.fullmatch(target):
        raise ValueError(f"invalid target: {target!r}")
    command = [
        "cargo",
        "build",
        "--release",
        "--locked",
        "-p",
        package,
        "--target",
        target,
    ]
    for feature in plugin_release_features(root, package):
        command.extend(["--features", feature])
    commands = [command, verify]
    if target.endswith("-linux-gnu"):
        commands.append([
            sys.executable, ".github/scripts/linux_compat.py",
            "--package", package, "--target", target,
        ])
    return commands


def write_json(path: str | None, value: dict) -> None:
    if not path:
        return
    output = Path(path)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def emit_github_output(path: str | None, values: dict) -> None:
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        for key, value in values.items():
            rendered = value
            if isinstance(value, bool):
                rendered = json.dumps(value)
            if isinstance(value, (dict, list)):
                rendered = json.dumps(value, separators=(",", ":"))
            handle.write(f"{key}={rendered}\n")


def gh_json(args: list[str]) -> object:
    result = subprocess.run(
        ["gh", "api", *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or "gh api failed"
        raise RuntimeError(detail)
    return json.loads(result.stdout)


def json_stream(text: str) -> list[object]:
    decoder = json.JSONDecoder()
    values = []
    index = 0
    while index < len(text):
        while index < len(text) and text[index].isspace():
            index += 1
        if index == len(text):
            return values
        value, index = decoder.raw_decode(text, index)
        values.append(value)
    return values


def gh_paginated_list(args: list[str]) -> list[dict]:
    result = subprocess.run(
        ["gh", "api", "--paginate", *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or "gh api failed"
        raise RuntimeError(detail)
    pages = json_stream(result.stdout)
    if any(not isinstance(page, list) for page in pages):
        raise RuntimeError("GitHub returned invalid paginated data")
    return [item for page in pages for item in page]


def source_runs(repo: str, sha: str, event: str = "push") -> dict[str, dict]:
    return platforms.newest_per_workflow(platforms.head_runs(repo, sha, event, gh_json))


def ci_run_jobs(repo: str, run_id: int) -> list[dict]:
    payload = gh_json(
        [
            "--method",
            "GET",
            f"/repos/{repo}/actions/runs/{run_id}/jobs",
            "-f",
            "per_page=100",
        ]
    )
    return list(payload.get("jobs", []))


def exact_ci_run(repo: str, run_id: int) -> dict:
    if run_id <= 0:
        raise ValueError(f"invalid CI run id: {run_id}")
    payload = gh_json(
        ["--method", "GET", f"/repos/{repo}/actions/runs/{run_id}"]
    )
    if not isinstance(payload, dict):
        raise RuntimeError("GitHub returned invalid workflow-run data")
    return payload


def require_triggered_provenance(run: dict, run_id: int, sha: str) -> None:
    expected = {
        "id": run_id,
        "event": "push",
        "status": "completed",
        "head_sha": sha,
        "conclusion": "success",
    }
    mismatches = [
        f"{name}={run.get(name)!r}"
        for name, value in expected.items()
        if run.get(name) != value
    ]
    if platforms.run_path(run) not in SOURCE_WORKFLOWS:
        mismatches.append(f"path={run.get('path')!r}")
    if mismatches:
        raise RuntimeError(
            f"triggering CI run {run_id} has invalid provenance: "
            + ", ".join(mismatches)
        )


def queue_ci_evidence(repo: str, sha: str, platform: str) -> None:
    runs = [run for key, run in source_runs(repo, sha, "merge_group").items() if key == platform]
    try:
        run = successful_ci_run(runs, sha)
    except RuntimeError as error:
        raise RuntimeError(
            f"the {platform} push run reused a merge queue verdict, but the merge queue {error}"
        ) from error
    if not tested_or_without_work(ci_run_jobs(repo, run["id"]), platform):
        raise RuntimeError(f"merge queue run {run.get('id')} did not test {platform}")


def batch_release_built(repo: str, sha: str) -> bool:
    payload = gh_json(
        [
            "--method",
            "GET",
            f"/repos/{repo}/commits/{sha}/check-runs",
            "-f",
            f"check_name={BATCH_BUILD_CHECK}",
            "-f",
            "filter=latest",
        ]
    )
    return any(
        check.get("conclusion") == "success"
        for check in payload.get("check_runs", [])
    )


def platform_evidence(repo: str, sha: str, platform: str, run: dict) -> None:
    jobs = ci_run_jobs(repo, run["id"])
    if reused_queue_verdict(jobs, platform):
        queue_ci_evidence(repo, sha, platform)
        if not batch_release_built(repo, sha):
            raise RuntimeError(f"the merge queue passed, but no batch release build covered {sha}")
    elif not tested_or_without_work(jobs, platform):
        raise RuntimeError(f"CI run {run.get('id')} did not test {platform}")


def settled_ci(repo: str, sha: str, runs: dict[str, dict]) -> dict:
    require_green_runs(runs, sha)
    refused = []
    for platform in green_platforms(runs, sha):
        try:
            platform_evidence(repo, sha, platform, runs[platform])
        except RuntimeError as error:
            refused.append(str(error))
            continue
        return runs["core"]
    raise RuntimeError("; ".join(refused))


def every_run_skipped(runs: dict[str, dict]) -> bool:
    return all(run.get("conclusion") == "skipped" for run in runs.values())


def source_ci_evidence(
    repo: str, sha: str, root: Path, run_id: int | None = None
) -> dict:
    if run_id is not None:
        run = exact_ci_run(repo, run_id)
        require_triggered_provenance(run, run_id, sha)
        evidence = settled_ci(repo, sha, source_runs(repo, sha))
        return {**evidence, "source_sha": sha, "ci_sha": sha}
    ci_sha = sha
    runs = source_runs(repo, ci_sha)
    if every_run_skipped(runs):
        try:
            ci_sha = plugin_version.verified_version_bump_parent(root, sha)
        except RuntimeError as bump_error:
            raise RuntimeError(
                f"CI has not succeeded for {sha}; parent CI fallback refused: {bump_error}"
            ) from bump_error
        runs = source_runs(repo, ci_sha)
    evidence = settled_ci(repo, ci_sha, runs)
    return {**evidence, "source_sha": sha, "ci_sha": ci_sha}


# A Versioning run waiting in the concurrency group is cancelled by the next
# one queued, so a run for an older push can cancel the run for main's head.
# Each run therefore releases main's head once the head passed CI. When the
# head has no successful CI run, its own Versioning run is still to come, it is
# a version bump commit, or it failed CI, and the Versioning run of the next
# commit that passes CI releases what is left.
def newest_source(repo: str, sha: str, run_id: int | None, head: str) -> dict:
    runs = source_runs(repo, head)
    if head == sha and every_run_skipped(runs):
        return {"sha": sha, "run_id": run_id, "superseded": False}
    try:
        require_green_runs(runs, head)
    except RuntimeError:
        return {"sha": sha, "run_id": run_id, "superseded": True}
    if head == sha:
        return {"sha": sha, "run_id": run_id, "superseded": False}
    return {"sha": head, "run_id": runs["core"]["id"], "superseded": False}


def lane_source(root: Path, sha: str) -> str:
    subject = plugin_version.run_git(["show", "-s", "--format=%s", sha], root).strip()
    if subject != plugin_version.VERSION_BUMP_SUBJECT:
        return sha
    return plugin_version.verified_version_bump_parent(root, sha)


def tag_commit(root: Path, tag: ReleaseTag) -> str | None:
    return plugin_version.git_output(["rev-parse", "-q", "--verify", f"refs/tags/{tag.value}^{{commit}}"], root)


def require_tags_free(root: Path, sha: str, tags: list[ReleaseTag]) -> None:
    taken = [tag.value for tag in tags if tag_commit(root, tag) not in (None, sha)]
    if taken:
        raise RuntimeError(f"these tags already point at another commit: {', '.join(taken)}")


def lane_check(
    root: Path, sha: str, tags: list[ReleaseTag], platform: str, statuses: list[dict]
) -> dict:
    if plugin_version.run_git(["rev-parse", "HEAD"], root).strip() != sha:
        raise RuntimeError(f"the checkout is not at {sha}")
    if plugin_version.git_output(["merge-base", "--is-ancestor", sha, "origin/main"], root) is None:
        raise RuntimeError(f"{sha} is not on main")
    if plugin_version.predates_lanes(root, sha):
        raise RuntimeError(f"{sha} predates the release lanes, so no lane releases it")
    wanted = []
    for tag in tags:
        existing = tag_commit(root, tag)
        if existing not in (None, sha):
            print(f"::warning::{tag.value} already points at {existing}, so this lane leaves it out", file=sys.stderr)
            continue
        if attested(tag, statuses, platform):
            print(f"::notice::{tag.value} is already attested for {platform}", file=sys.stderr)
            continue
        wanted.append(tag)
    plan = candidate_plan(root, wanted, platform)
    return {
        "tags": " ".join(plan["tags"]),
        "plugin_matrix": plan["plugin_matrix"],
        "has_plugins": plan["has_plugins"],
        "has_qol_tray": bool(plan["host_kinds"]),
        "qol_tray_tag": plan["qol_tray_tag"] if plan["host_kinds"] else "",
        "source_sha": lane_source(root, sha),
    }


def source_tested(repo: str, sha: str, platform: str) -> bool:
    runs = source_runs(repo, sha)
    wanted = {"core": runs.get("core") or {}, platform: runs.get(platform) or {}}
    for run in wanted.values():
        if run.get("status") == "completed" and run.get("conclusion") not in ("success", "cancelled"):
            raise RuntimeError(f"CI run {run.get('id')} for {sha} ended {run.get('conclusion')}")
    if not all(succeeded(run, sha) for run in wanted.values()):
        return False
    platform_evidence(repo, sha, platform, wanted[platform])
    return True


def await_source_ci(repo: str, sha: str, platform: str, sleep=time.sleep, clock=time.monotonic) -> None:
    deadline = clock() + SOURCE_WAIT_SECONDS
    while not source_tested(repo, sha, platform):
        if clock() >= deadline:
            raise RuntimeError(f"CI for {platform} did not finish on {sha} in time")
        sleep(SOURCE_POLL_SECONDS)


def commit_statuses(repo: str, sha: str) -> list[dict]:
    return gh_paginated_list(
        [
            "--method",
            "GET",
            f"/repos/{repo}/commits/{sha}/statuses",
            "-f",
            "per_page=100",
        ]
    )


def attempt_jobs(repo: str, run_id: int, attempt: int) -> list[dict]:
    payload = gh_json(
        [
            "--method",
            "GET",
            f"/repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs",
            "-f",
            "per_page=100",
        ]
    )
    return list(payload.get("jobs", []))


def job_annotations(repo: str, job_id: int) -> list[dict]:
    payload = gh_json(["--method", "GET", f"/repos/{repo}/check-runs/{job_id}/annotations"])
    return list(payload) if isinstance(payload, list) else []


def main_holds_only_version_bumps_after(repo: str, sha: str) -> bool:
    compare = gh_json(["--method", "GET", f"/repos/{repo}/compare/{sha}...main"])
    if compare.get("status") not in ("identical", "ahead"):
        return False
    return all(
        (commit.get("commit") or {}).get("message", "").split("\n", 1)[0].strip()
        == plugin_version.VERSION_BUMP_SUBJECT
        for commit in compare.get("commits") or []
    )


def unstarted_rerun_plan(
    run: dict, attempt: int, jobs: list[dict], annotations_of, main_unmoved
) -> tuple[list[str], str]:
    if run.get("status") != "completed" or run.get("conclusion") != "failure":
        return [], f"the run ended {run.get('conclusion')}, not failure"
    if run.get("run_attempt") != attempt:
        return [], f"attempt {attempt} is not the run's latest, {run.get('run_attempt')}"
    if attempt > MAX_RERUNS:
        return [], f"the run was rerun {attempt - 1} times already"
    failed, ran_jobs = failed_and_ran(jobs, annotations_of)
    if not failed:
        return [], "no job failed"
    ran = [job["name"] for job in ran_jobs]
    if ran:
        return [], f"{', '.join(ran)} ran and failed, which a rerun does not fix"
    committed = any(
        (job.get("name") == TAG_JOB and job.get("conclusion") == "success")
        or (job.get("name") == DISPATCH_JOB and job.get("conclusion") != "skipped")
        for job in jobs
    )
    if not committed and not main_unmoved():
        return [], (
            "main moved past this run's source, so the Versioning run of the next "
            "commit that passes CI releases what this run left untagged"
        )
    names = [job["name"] for job in failed]
    return names, f"GitHub never started {', '.join(names)}: rerunning"


def rerun_unstarted(repo: str, run_id: int, attempt: int) -> str:
    run = exact_ci_run(repo, run_id)
    lane = platforms.run_path(run) == LANE_WORKFLOW_PATH
    if lane:
        checks = main_run_checks(run, run_id, repo, LANE_WORKFLOW_PATH, LANE_EVENTS)
        require_checks(run_id, "a release lane run", checks)
    else:
        require_candidate_run(run, run_id, repo)
    names, reason = unstarted_rerun_plan(
        run,
        attempt,
        attempt_jobs(repo, run_id, attempt),
        lambda job: job_annotations(repo, job["id"]),
        lambda: lane or main_holds_only_version_bumps_after(repo, run["head_sha"]),
    )
    if names:
        gh_json(["--method", "POST", f"/repos/{repo}/actions/runs/{run_id}/rerun-failed-jobs"])
    return reason


def post_status(repo: str, sha: str, context: str, state: str, description: str, target_url: str) -> dict:
    return gh_json(
        [
            "--method",
            "POST",
            f"/repos/{repo}/statuses/{sha}",
            "-f",
            f"state={state}",
            "-f",
            f"context={context}",
            "-f",
            f"description={description}",
            "-f",
            f"target_url={target_url}",
        ]
    )


def require_run_url(repo: str, target_url: str) -> None:
    if not target_url.startswith(f"https://github.com/{repo}/actions/runs/"):
        raise ValueError(f"invalid workflow run URL: {target_url!r}")


def attest(
    repo: str,
    sha: str,
    tags: list[ReleaseTag],
    target_url: str,
    platform: str,
) -> list[dict]:
    require_run_url(repo, target_url)
    return [
        post_status(
            repo, sha, attestation_context(tag, platform), "success",
            "Release candidate passed", target_url,
        )
        for tag in tags
    ]


def fail_attestations(
    repo: str, sha: str, tags: list[ReleaseTag], platform: str, target_url: str
) -> list[str]:
    require_run_url(repo, target_url)
    statuses = commit_statuses(repo, sha)
    failed = [tag for tag in tags if not attested(tag, statuses, platform)]
    for tag in failed:
        post_status(
            repo, sha, attestation_context(tag, platform), "failure",
            "Release candidate failed", target_url,
        )
    return [tag.value for tag in failed]


def tray_ready(repo: str, sha: str, tags: list[ReleaseTag]) -> bool:
    statuses = commit_statuses(repo, sha)
    return any(
        tag.unit_id == HOST_ID
        and all(attested(tag, statuses, platform) for platform in platforms.PLATFORMS)
        for tag in tags
    )


def release_lanes(
    repo: str, root: Path, sha: str, tag: ReleaseTag, only: str | None = None
) -> list[dict]:
    statuses = commit_statuses(repo, sha)
    if plugin_version.predates_lanes(root, sha):
        if only:
            raise RuntimeError(f"{tag.value} predates the release lanes, so it has no {only} release of its own")
        status = require_attestation(tag, statuses, repo)
        run_id = attestation_run_id(status["target_url"], repo)
        require_candidate_run(exact_ci_run(repo, run_id), run_id, repo)
        return [{"os": "all", "run": run_id, "legacy": True}]
    declared = declared_platforms(root, tag)
    if only and only not in declared:
        raise RuntimeError(f"{tag.value} does not build for {only}")
    lanes = []
    for platform in [only] if only else declared:
        status = require_attestation(tag, statuses, repo, platform)
        run_id = attestation_run_id(status["target_url"], repo)
        require_lane_run(exact_ci_run(repo, run_id), run_id, repo, platform, sha)
        require_attest_job(platforms.run_jobs(repo, run_id, gh_json), run_id)
        lanes.append({"os": platform, "run": run_id, "legacy": False})
    return lanes


def tray_package_dir(root: Path) -> Path:
    return linux_compat.target_dir(root) / LINUX_TARGET / "debian"


def drop_kept_tray_outputs(root: Path) -> None:
    packages = tray_package_dir(root)
    if packages.exists():
        shutil.rmtree(packages)
    for binary in linux_compat.release_binaries(root, "qol-tray", LINUX_TARGET):
        binary.unlink(missing_ok=True)


def require_one_tray_package(root: Path) -> None:
    found = sorted(path.name for path in tray_package_dir(root).glob("*.deb"))
    if len(found) != 1:
        raise RuntimeError(f"cargo deb left {len(found)} packages, not one: {', '.join(found)}")


def execute_build(
    root: Path,
    kind: str,
    package: str | None,
    target: str | None,
    report_path: str,
) -> None:
    started_at = utc_now()
    commands = build_commands(root, kind, package, target)
    report = {
        "name": "release-build",
        "started_at": started_at,
        "finished_at": "",
        "status": "failed",
        "inputs": {
            "kind": kind,
            "package": package,
            "target": target,
            "root": str(root),
            "machine": os.environ.get("RUNNER_ENVIRONMENT", "unknown"),
        },
        "artifacts": {},
        "commands": commands,
        "next": [],
    }
    try:
        if kind == "qol-tray-linux":
            drop_kept_tray_outputs(root)
        for command in commands:
            result = subprocess.run(command, cwd=root, check=False)
            if result.returncode != 0:
                raise RuntimeError(
                    f"{' '.join(command)} failed with exit code {result.returncode}"
                )
        if kind == "qol-tray-linux":
            require_one_tray_package(root)
    except (OSError, RuntimeError, ValueError):
        report["finished_at"] = utc_now()
        write_json(report_path, report)
        raise
    report["finished_at"] = utc_now()
    report["status"] = "pass"
    write_json(report_path, report)


def target_plugins(plan: dict, target: str) -> list[dict]:
    for row in plan["plugin_matrix"]["include"]:
        if row["target"] == target:
            return row["plugins"]
    raise ValueError(f"no plugin candidate builds for {target}")


# Reads the graph the release build compiles, so a gpui dependency behind a
# release feature still ships the font license.
def uses_gpui(root: Path, package: str, target: str) -> bool:
    command = ["cargo", "tree", "--locked", "-p", package, "--target", target]
    for feature in plugin_release_features(root, package):
        command.extend(["--features", feature])
    result = subprocess.run(
        [*command, "-e", "normal", "--prefix", "none"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"cargo tree -p {package} failed: {result.stderr.strip()}")
    return any(line.startswith("qol-gpui v") for line in result.stdout.splitlines())


def plugin_binary(root: Path, plugin: dict, target: str) -> Path:
    return linux_compat.target_dir(root) / target / "release" / f"{plugin['bin_name']}{plugin['ext']}"


def stage_plugin_files(root: Path, plugin: dict, target: str, dist_dir: Path) -> Path:
    files = dist_dir / plugin["tag"]
    files.mkdir(parents=True, exist_ok=True)
    binary = plugin_binary(root, plugin, target)
    shutil.copy(binary, files / f"{plugin['artifact_name']}{plugin['ext']}")
    if uses_gpui(root, plugin["package"], target):
        shutil.copy(root / GPUI_FONT_LICENSE, files / "IBM-Plex-OFL.txt")
    return files


def build_plugins(
    root: Path,
    tags: list[ReleaseTag],
    target: str,
    report_dir: Path,
    dist_dir: Path,
    github_output: str | None,
) -> None:
    plugins = target_plugins(candidate_plan(root, tags), target)
    if len(plugins) > UPLOAD_SLOTS:
        raise RuntimeError(
            f"{len(plugins)} plugins build for {target}, but plugin_candidate "
            f"has {UPLOAD_SLOTS} upload slots"
        )
    outputs = {}
    failed = []
    for plugin in plugins:
        try:
            plugin_binary(root, plugin, target).unlink(missing_ok=True)
            execute_build(
                root,
                "plugin",
                plugin["package"],
                target,
                str(report_dir / f"{plugin['tag']}.json"),
            )
            files = stage_plugin_files(root, plugin, target, dist_dir)
        except (OSError, RuntimeError, ValueError) as error:
            failed.append(plugin["tag"])
            print(f"::error::{plugin['tag']} ({target}) failed: {error}", file=sys.stderr)
            continue
        slot = len(outputs) // 2
        outputs[f"dist_name_{slot}"] = f"dist-{plugin['tag']}-{target}"
        outputs[f"dist_path_{slot}"] = str(files)
        print(f"{plugin['tag']} ({target}) passed")
    emit_github_output(github_output, {**outputs, "failed": " ".join(failed)})


def plan_command(args: argparse.Namespace) -> None:
    started_at = utc_now()
    tags = parse_release_tags(args.tags)
    plan = candidate_plan(Path(args.root).resolve(), tags)
    outputs = {
        "plugin_matrix": plan["plugin_matrix"],
        "has_plugins": plan["has_plugins"],
        "has_qol_tray": plan["has_qol_tray"],
        "qol_tray_tag": plan["qol_tray_tag"],
        "lanes": " ".join(plan_lanes(plan)),
    }
    emit_github_output(args.github_output, outputs)
    report = {
        "name": "release-candidate-plan",
        "started_at": started_at,
        "finished_at": utc_now(),
        "status": "pass",
        "inputs": {"root": str(Path(args.root).resolve()), "tags": plan["tags"]},
        "artifacts": {"plan": plan},
        "commands": [],
        "next": ["build"],
    }
    write_json(args.report, report)
    print(json.dumps(plan, indent=2, sort_keys=True))


def source_ci_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    started_at = utc_now()
    root = Path(args.root).resolve()
    evidence = source_ci_evidence(repo, sha, root, args.run_id)
    report = {
        "name": "release-source-ci",
        "started_at": started_at,
        "finished_at": utc_now(),
        "status": "pass",
        "inputs": {"repo": repo, "source_sha": sha, "root": str(root)},
        "artifacts": {
            "ci_sha": evidence["ci_sha"],
            "run_id": evidence["id"],
            "run_url": evidence["html_url"],
        },
        "commands": [],
        "next": ["version"],
    }
    write_json(args.report, report)
    print(
        f"CI passed for {sha} via {evidence['ci_sha']}: "
        f"{evidence['html_url']}"
    )


def newest_source_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    head = validate_sha(args.head)
    source = newest_source(repo, sha, args.run_id, head)
    emit_github_output(
        args.github_output,
        {
            "sha": source["sha"],
            "run_id": source["run_id"] or "",
            "superseded": source["superseded"],
        },
    )
    if source["superseded"] and sha == head:
        print(
            f"::notice::{sha} has not passed the core checks and a platform yet, or failed them; "
            "a later test run releases it"
        )
    elif source["superseded"]:
        print(
            f"::notice::main moved past {sha} to {head}, which has no successful CI run; "
            "the Versioning run of the next commit that passes CI releases what is left"
        )
    elif source["sha"] != sha:
        print(
            f"::notice::main moved past {sha} to {head}, which passed CI in run "
            f"{source['run_id']}, so this run releases {head}"
        )


def lane_check_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    tags = parse_release_tags(args.tags)
    outputs = lane_check(Path(args.root).resolve(), sha, tags, args.os, commit_statuses(repo, sha))
    emit_github_output(args.github_output, outputs)
    print(json.dumps(outputs, indent=2, sort_keys=True))


def await_source_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    await_source_ci(repo, sha, args.os)
    print(f"The {args.os} tests passed on {sha}")


def attest_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    tags = parse_release_tags(args.tags)
    root = Path(args.root).resolve()
    started_at = utc_now()
    plan = candidate_plan(root, tags, args.os)
    if plan["tags"] != [tag.value for tag in tags]:
        raise RuntimeError(
            f"the {args.os} lane builds {' '.join(plan['tags'])}, not {args.tags}"
        )
    reports = Path(args.build_reports)
    require_candidate_builds(plan, reports)
    require_tags_free(root, sha, tags)
    machine = build_machine(reports, "release-build-report.json") if plan["host_kinds"] else ""
    statuses = attest(repo, sha, tags, args.target_url, args.os)
    emit_github_output(args.github_output, {"machine": machine})
    report = {
        "name": "release-candidate-attestation",
        "started_at": started_at,
        "finished_at": utc_now(),
        "status": "pass",
        "inputs": {
            "repo": repo,
            "sha": sha,
            "os": args.os,
            "tags": [tag.value for tag in tags],
        },
        "artifacts": {
            "contexts": [attestation_context(tag, args.os) for tag in tags],
            "target_url": args.target_url,
            "status_ids": [status.get("id") for status in statuses],
        },
        "commands": [],
        "next": ["tag", "dispatch"],
    }
    write_json(args.report, report)


def ready_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    tags = parse_release_tags(args.tags)
    tray = tray_ready(repo, sha, tags)
    emit_github_output(args.github_output, {"tray_ready": tray})
    print(f"qol-tray ready to release: {json.dumps(tray)}")


def verify_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    sha = validate_sha(args.sha)
    tag = parse_release_tags(args.tag)[0]
    started_at = utc_now()
    lanes = release_lanes(repo, Path(args.root).resolve(), sha, tag, args.os)
    runs = {platform: lane["run"] for lane in lanes if lane["legacy"] for platform in platforms.PLATFORMS}
    runs.update({lane["os"]: lane["run"] for lane in lanes if not lane["legacy"]})
    legacy = any(lane["legacy"] for lane in lanes)
    outputs = {
        "lanes": lanes,
        "legacy": legacy,
        **{f"{platform}_run": runs.get(platform, "") for platform in platforms.PLATFORMS},
    }
    if legacy:
        outputs["run_id"] = lanes[0]["run"]
    emit_github_output(args.github_output, outputs)
    report = {
        "name": "release-candidate-verification",
        "started_at": started_at,
        "finished_at": utc_now(),
        "status": "pass",
        "inputs": {"repo": repo, "sha": sha, "tag": tag.value, "os": args.os},
        "artifacts": {"lanes": lanes},
        "commands": [],
        "next": ["publish"],
    }
    write_json(args.report, report)
    named = ", ".join(f"{lane['os']} from run {lane['run']}" for lane in lanes)
    print(f"Verified {tag.value} at {sha}: {named}")


def build_machine_command(args: argparse.Namespace) -> None:
    reports = Path(args.reports)
    if args.require:
        machine = require_build_machine(reports, args.name, os.environ.get("RUNNER_ENVIRONMENT", "unknown"))
    else:
        machine = build_machine(reports, args.name)
    emit_github_output(args.github_output, {"machine": machine})
    print(f"{args.name} was built on a {machine} machine")


def release_files_command(args: argparse.Namespace) -> None:
    tag = parse_release_tags(args.tag)[0]
    started_at = utc_now()
    root = Path(args.root).resolve()
    platform = None if args.os in (None, "all") else args.os
    files = require_release_files(root, tag, Path(args.files), platform)
    report = {
        "name": "release-files",
        "started_at": started_at,
        "finished_at": utc_now(),
        "status": "pass",
        "inputs": {"root": str(root), "tag": tag.value, "files": args.files, "os": args.os},
        "artifacts": {"files": files},
        "commands": [],
        "next": ["publish"],
    }
    write_json(args.report, report)
    print(f"{tag.value} has every candidate file: {', '.join(files)}")


def rerun_unstarted_command(args: argparse.Namespace) -> None:
    repo = validate_repo(args.repo)
    print(f"run {args.run_id} attempt {args.attempt}: {rerun_unstarted(repo, args.run_id, args.attempt)}")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)

    plan = commands.add_parser("plan")
    plan.add_argument("--root", default=".")
    plan.add_argument("--tags", required=True)
    plan.add_argument("--report")
    plan.add_argument(
        "--github-output", default=os.environ.get("GITHUB_OUTPUT")
    )
    plan.set_defaults(handler=plan_command)

    source_ci = commands.add_parser("verify-source-ci")
    source_ci.add_argument("--repo", required=True)
    source_ci.add_argument("--sha", required=True)
    source_ci.add_argument("--run-id", type=int)
    source_ci.add_argument("--root", default=".")
    source_ci.add_argument("--report")
    source_ci.set_defaults(handler=source_ci_command)

    newest = commands.add_parser("newest-source")
    newest.add_argument("--repo", required=True)
    newest.add_argument("--sha", required=True)
    newest.add_argument("--head", required=True)
    newest.add_argument("--run-id", type=int)
    newest.add_argument(
        "--github-output", default=os.environ.get("GITHUB_OUTPUT")
    )
    newest.set_defaults(handler=newest_source_command)

    check = commands.add_parser("lane-check")
    check.add_argument("--repo", required=True)
    check.add_argument("--sha", required=True)
    check.add_argument("--tags", required=True)
    check.add_argument("--os", choices=platforms.PLATFORMS, required=True)
    check.add_argument("--root", default=".")
    check.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))
    check.set_defaults(handler=lane_check_command)

    await_source = commands.add_parser("await-source-ci")
    await_source.add_argument("--repo", required=True)
    await_source.add_argument("--sha", required=True)
    await_source.add_argument("--os", choices=platforms.PLATFORMS, required=True)
    await_source.set_defaults(handler=await_source_command)

    create = commands.add_parser("attest")
    create.add_argument("--repo", required=True)
    create.add_argument("--sha", required=True)
    create.add_argument("--tags", required=True)
    create.add_argument("--os", choices=platforms.PLATFORMS, required=True)
    create.add_argument("--root", default=".")
    create.add_argument("--target-url", required=True)
    create.add_argument("--build-reports", required=True)
    create.add_argument("--report")
    create.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))
    create.set_defaults(handler=attest_command)

    ready = commands.add_parser("ready")
    ready.add_argument("--repo", required=True)
    ready.add_argument("--sha", required=True)
    ready.add_argument("--tags", required=True)
    ready.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))
    ready.set_defaults(handler=ready_command)

    machine = commands.add_parser("build-machine")
    machine.add_argument("--reports", required=True)
    machine.add_argument("--name", required=True)
    machine.add_argument("--require", action="store_true")
    machine.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))
    machine.set_defaults(handler=build_machine_command)

    verify = commands.add_parser("verify")
    verify.add_argument("--repo", required=True)
    verify.add_argument("--sha", required=True)
    verify.add_argument("--tag", required=True)
    verify.add_argument("--os", choices=platforms.PLATFORMS)
    verify.add_argument("--root", default=".")
    verify.add_argument("--report")
    verify.add_argument(
        "--github-output", default=os.environ.get("GITHUB_OUTPUT")
    )
    verify.set_defaults(handler=verify_command)

    release_files = commands.add_parser("require-release-files")
    release_files.add_argument("--root", default=".")
    release_files.add_argument("--tag", required=True)
    release_files.add_argument("--files", required=True)
    release_files.add_argument("--os", choices=[*platforms.PLATFORMS, "all"])
    release_files.add_argument("--report")
    release_files.set_defaults(handler=release_files_command)

    rerun = commands.add_parser("rerun-unstarted")
    rerun.add_argument("--repo", required=True)
    rerun.add_argument("--run-id", type=int, required=True)
    rerun.add_argument("--attempt", type=int, required=True)
    rerun.set_defaults(handler=rerun_unstarted_command)

    build = commands.add_parser("build")
    build.add_argument(
        "--kind",
        choices=["plugin", "qol-tray-linux", "qol-tray-macos", "qol-tray-windows"],
        required=True,
    )
    build.add_argument("--package")
    build.add_argument("--target")
    build.add_argument("--root", default=".")
    build.add_argument("--report", required=True)
    build.set_defaults(
        handler=lambda args: execute_build(
            Path(args.root).resolve(),
            args.kind,
            args.package,
            args.target,
            args.report,
        )
    )

    plugins = commands.add_parser("build-plugins")
    plugins.add_argument("--root", default=".")
    plugins.add_argument("--tags", required=True)
    plugins.add_argument("--target", required=True)
    plugins.add_argument("--report-dir", required=True)
    plugins.add_argument("--dist-dir", required=True)
    plugins.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))
    plugins.set_defaults(
        handler=lambda args: build_plugins(
            Path(args.root).resolve(),
            parse_release_tags(args.tags),
            args.target,
            Path(args.report_dir),
            Path(args.dist_dir),
            args.github_output,
        )
    )
    return parser


def main() -> int:
    args = build_parser().parse_args()
    try:
        args.handler(args)
    except Exception as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
