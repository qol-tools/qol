#!/usr/bin/env python3
"""Compute and apply monorepo plugin version bumps."""
from __future__ import annotations

import argparse
import functools
import os
import re
import subprocess
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Iterable, TypeVar

SEMVER_RE = re.compile(r"^([0-9]+)\.([0-9]+)\.([0-9]+)$")
BREAKING_SUBJECT_RE = re.compile(r"^[a-z0-9_-]+(\([^)]+\))?!:", re.IGNORECASE)
BREAKING_BODY_RE = re.compile(r"(^|\n)BREAKING[ -]CHANGE:", re.IGNORECASE)
FEATURE_SUBJECT_RE = re.compile(r"^feat(\([^)]+\))?:", re.IGNORECASE)
RELEASABLE_SUBJECT_RE = re.compile(r"^(feat|fix|perf|revert)(\([^)]+\))?!?:", re.IGNORECASE)
# GitHub titles a revert pull request `Revert "<subject>"`. It releases when
# the subject it reverts would, under that subject's scope, and as a patch.
REVERT_TITLE_RE = re.compile(r'^Revert "(?P<subject>.*)"(?: \(#[0-9]+\))?$')
RELEASE_SUBJECT_RE = re.compile(r"^chore\(release\):", re.IGNORECASE)
SQUASHED_SUBJECT_RE = re.compile(r"^\* (\S.*)$", re.MULTILINE)
SCOPE_RE = re.compile(r"^[a-z0-9_-]+\((?P<scope>[^)]*)\)!?:", re.IGNORECASE)
UMBRELLA_SCOPES = frozenset({"workspace", "build", "ci", "deps", "dev", "emu", "settings"})

DEPENDENCY_TABLES = {"dependencies", "build-dependencies"}
WORKSPACE_HACK_PACKAGE = "workspace-hack"
PLUGIN_ID_RE = re.compile(r"^[a-z0-9][a-z0-9-]*$")
PLUGIN_ID_PREFIX = "qol-"
LEGACY_PLUGIN_ID_PREFIX = "plugin-"
ROOT_MANIFEST = "Cargo.toml"
ROOT_LOCKFILE = "Cargo.lock"
ROOT_MANIFEST_AFFECT_ALL_SECTIONS = {"profile", "patch"}
ROOT_WORKSPACE_AFFECT_ALL_FIELDS = {"resolver", "members", "exclude", "package"}
ROOT_WORKSPACE_CLASSIFIED_FIELDS = ROOT_WORKSPACE_AFFECT_ALL_FIELDS | {"dependencies"}
GLOBAL_FILES_AFFECT_ALL = {
    "rust-toolchain",
    "rust-toolchain.toml",
}
GLOBAL_PREFIXES_AFFECT_ALL = (".cargo/",)
VERSION_BUMP_SUBJECT = "chore(plugins): bump plugin versions"
ATTESTATION_PREFIX = "qol/release-candidate"
LANE_WORKFLOW_PATH = ".github/workflows/release-lane.yml"
VERSION_BUMP_BOT_NAME = "github-actions[bot]"
VERSION_BUMP_BOT_EMAIL = "41898282+github-actions[bot]@users.noreply.github.com"
VERSION_BUMP_IDENTITY = (
    VERSION_BUMP_BOT_NAME,
    VERSION_BUMP_BOT_EMAIL,
    VERSION_BUMP_BOT_NAME,
    VERSION_BUMP_BOT_EMAIL,
    VERSION_BUMP_SUBJECT,
)
VERSION_BUMP_FORMAT = "%P%x1f%an%x1f%ae%x1f%cn%x1f%ce%x1f%s"
VERSION_CARGO_MANIFEST_RE = re.compile(
    r"^(?:apps/tray|plugins/[A-Za-z0-9_.-]+)/Cargo\.toml$"
)
VERSION_PLUGIN_MANIFEST_RE = re.compile(
    r"^plugins/[A-Za-z0-9_.-]+/plugin\.toml$"
)


@functools.cache
def auto_excluded_plugin_ids() -> set[str]:
    lib = Path(__file__).resolve().parents[2] / "libs/conventions/src/lib.rs"
    match = re.search(
        r"RESERVED_PLUGIN_IDS:\s*&\[&str\]\s*=\s*&\[(.*?)\]", lib.read_text(), re.DOTALL
    )
    if not match:
        raise RuntimeError("RESERVED_PLUGIN_IDS not found in qol-conventions")
    return set(re.findall(r'"([^"]+)"', match.group(1)))

HOST_RELEASE_UNITS = (("qol-tray", "apps/tray"),)


@dataclass(frozen=True)
class Commit:
    sha: str
    subject: str
    body: str


@dataclass
class Package:
    name: str
    directory: Path
    rel_dir: str
    manifest: Path
    deps: set[str]
    external_deps: set[str]


@dataclass(frozen=True)
class ReleaseUnit:
    id: str
    directory: Path
    package_name: str
    cargo_manifest: Path
    cargo_version: str
    plugin_manifest: Path | None = None
    plugin_version: str | None = None


@dataclass(frozen=True)
class ReleasePlan:
    unit: ReleaseUnit
    old_version: str
    new_version: str
    tag: str
    bump: str
    commit_count: int


@dataclass(frozen=True)
class RootImpact:
    affects_all: bool
    dependencies: frozenset[str]


def run_git(args: list[str], root: Path) -> str:
    result = subprocess.run(
        ["git", "-C", str(root), *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        message = result.stderr.strip() or result.stdout.strip() or "git failed"
        command = " ".join(["git", "-C", str(root), *args])
        raise RuntimeError(f"{command} failed: {message}")
    return result.stdout


def git_output(args: list[str], root: Path) -> str | None:
    result = subprocess.run(
        ["git", "-C", str(root), *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return None
    return result.stdout.strip()


def parse_semver(version: str) -> tuple[int, int, int]:
    match = SEMVER_RE.match(version.strip())
    if not match:
        raise ValueError(f"Invalid semver: {version}")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def increment_semver(version: str, bump: str) -> str:
    major, minor, patch = parse_semver(version)
    if bump == "major":
        return f"{major + 1}.0.0"
    if bump == "minor":
        return f"{major}.{minor + 1}.0"
    if bump == "patch":
        return f"{major}.{minor}.{patch + 1}"
    raise ValueError(f"Invalid bump: {bump}")


def version_greater(left: str, right: str) -> bool:
    return parse_semver(left) > parse_semver(right)


def next_available_version(version: str, existing_tags: Iterable[str], prefix: str) -> str:
    major, minor, patch = parse_semver(version)
    tags = {tag.strip() for tag in existing_tags if tag.strip()}
    candidate = f"{major}.{minor}.{patch}"
    while f"{prefix}{candidate}" in tags:
        patch += 1
        candidate = f"{major}.{minor}.{patch}"
    return candidate


def is_release_commit(commit: Commit) -> bool:
    return RELEASE_SUBJECT_RE.match(commit.subject.strip()) is not None


def commit_subjects(commit: Commit) -> list[str]:
    return [commit.subject.strip(), *SQUASHED_SUBJECT_RE.findall(commit.body or "")]


def reverted_subject(subject: str) -> str:
    while match := REVERT_TITLE_RE.match(subject):
        subject = match.group("subject")
    return subject


def is_releasable_commit(commit: Commit) -> bool:
    if is_release_commit(commit):
        return False
    if BREAKING_BODY_RE.search(commit.body or ""):
        return True
    return any(
        BREAKING_SUBJECT_RE.match(subject) or RELEASABLE_SUBJECT_RE.match(subject)
        for subject in map(reverted_subject, commit_subjects(commit))
    )


def detect_bump(commits: list[Commit]) -> str:
    bump = "patch"
    for commit in commits:
        subjects = commit_subjects(commit)
        if BREAKING_BODY_RE.search(commit.body or "") or any(
            BREAKING_SUBJECT_RE.match(subject) for subject in subjects
        ):
            return "major"
        if any(FEATURE_SUBJECT_RE.match(subject) for subject in subjects):
            bump = "minor"
    return bump


def toml_at(path: Path) -> dict:
    return tomllib.loads(path.read_text())


def package_version(manifest: Path) -> str:
    return str(toml_at(manifest)["package"]["version"])


def plugin_version(manifest: Path) -> str:
    return str(toml_at(manifest)["plugin"]["version"])


def update_table_version(path: Path, table: str, version: str) -> None:
    text = path.read_text()
    match = re.search(rf"(?ms)^\[{re.escape(table)}\]\n.*?(?=^\[|\Z)", text)
    if not match:
        raise RuntimeError(f"Could not find [{table}] in {path}")
    section = match.group(0)
    next_text, count = re.subn(
        r'(?m)^version = "[^"]+"',
        f'version = "{version}"',
        section,
        count=1,
    )
    if count != 1:
        raise RuntimeError(f"Could not update [{table}].version in {path}")
    path.write_text(text[: match.start()] + next_text + text[match.end() :])


def update_lock_version(lockfile: Path, package: str, old: str, new: str) -> None:
    if not lockfile.exists():
        return
    text = lockfile.read_text()
    blocks = text.split("[[package]]")
    changed = False
    for index, block in enumerate(blocks):
        if index == 0:
            continue
        if f'name = "{package}"' not in block:
            continue
        next_block, count = re.subn(
            rf'(?m)^version = "{re.escape(old)}"$',
            f'version = "{new}"',
            block,
            count=1,
        )
        if count:
            blocks[index] = next_block
            changed = True
            break
    if not changed:
        raise RuntimeError(
            f"Could not update {package} {old}->{new} in {lockfile.relative_to(lockfile.parent)}"
        )
    lockfile.write_text("[[package]]".join(blocks))


def workspace_members(root: Path) -> list[Path]:
    workspace = toml_at(root / "Cargo.toml")["workspace"]
    manifests: list[Path] = []
    for member in workspace.get("members", []):
        for path in sorted(root.glob(member)):
            manifest = path / "Cargo.toml"
            if manifest.exists():
                manifests.append(manifest)
    return manifests


def dependency_tables(value: object) -> Iterable[dict]:
    if not isinstance(value, dict):
        return
    for key, item in value.items():
        if key in DEPENDENCY_TABLES and isinstance(item, dict):
            yield item
        elif key == "target" and isinstance(item, dict):
            for target in item.values():
                yield from dependency_tables(target)


def load_packages(root: Path) -> dict[str, Package]:
    root = root.resolve()
    packages: dict[str, Package] = {}
    manifests = workspace_members(root)
    manifest_to_name: dict[Path, str] = {}

    for manifest in manifests:
        data = toml_at(manifest)
        name = str(data["package"]["name"])
        directory = manifest.parent.resolve()
        rel_dir = directory.relative_to(root).as_posix()
        packages[name] = Package(
            name=name,
            directory=directory,
            rel_dir=rel_dir,
            manifest=manifest,
            deps=set(),
            external_deps=set(),
        )
        manifest_to_name[manifest.resolve()] = name

    for package in packages.values():
        data = toml_at(package.manifest)
        for deps in dependency_tables(data):
            for dep_key, spec in deps.items():
                if dep_key == WORKSPACE_HACK_PACKAGE:
                    continue
                dep_name = dep_key
                if isinstance(spec, dict):
                    if "path" in spec:
                        manifest = (package.directory / str(spec["path"]) / "Cargo.toml").resolve()
                        resolved = manifest_to_name.get(manifest)
                        if resolved:
                            package.deps.add(resolved)
                        continue
                    dep_name = str(spec.get("package", dep_key))
                if dep_name in packages:
                    package.deps.add(dep_name)
                else:
                    package.external_deps.add(dep_name)

    return packages


def owning_package(path: str, packages: dict[str, Package]) -> str | None:
    best_name: str | None = None
    best_len = -1
    for name, package in packages.items():
        rel = package.rel_dir
        if path == rel or path.startswith(rel + "/"):
            if len(rel) > best_len:
                best_name = name
                best_len = len(rel)
    return best_name


def dependency_closure(package_name: str, packages: dict[str, Package]) -> set[str]:
    closure: set[str] = set()
    stack = [package_name]
    while stack:
        current = stack.pop()
        if current in closure:
            continue
        closure.add(current)
        stack.extend(packages[current].deps)
    return closure


def cached_dependency_closure(
    package_name: str,
    packages: dict[str, Package],
    closure_cache: dict[str, set[str]],
) -> set[str]:
    if package_name not in closure_cache:
        closure_cache[package_name] = dependency_closure(package_name, packages)
    return closure_cache[package_name]


CommitFact = TypeVar("CommitFact")


def cached_per_commit(
    cache: dict[str, CommitFact],
    compute: Callable[[Path, str], CommitFact],
    root: Path,
    sha: str,
) -> CommitFact:
    if sha not in cache:
        cache[sha] = compute(root, sha)
    return cache[sha]


def package_uses_dependency(
    package_name: str,
    dependency: str,
    packages: dict[str, Package],
    closure_cache: dict[str, set[str]],
) -> bool:
    closure = cached_dependency_closure(package_name, packages, closure_cache)
    if dependency in closure:
        return True
    return any(dependency in packages[name].external_deps for name in closure)


def parent_of_commit(root: Path, sha: str) -> str | None:
    output = run_git(["rev-list", "--parents", "-n", "1", sha], root).strip()
    parts = output.split()
    return parts[1] if len(parts) > 1 else None


def file_at_commit(root: Path, sha: str, path: str) -> str | None:
    return git_output(["show", f"{sha}:{path}"], root)


def toml_from_git(root: Path, sha: str, path: str) -> dict | None:
    text = file_at_commit(root, sha, path)
    if text is None:
        return None
    return tomllib.loads(text)


def version_bump_commit(root: Path, sha: str) -> tuple[str, set[str]]:
    metadata = run_git(
        ["show", "-s", f"--format={VERSION_BUMP_FORMAT}", sha],
        root,
    ).strip()
    values = metadata.split("\x1f")
    if len(values) != 6:
        raise RuntimeError(f"invalid version bump metadata for {sha}")
    (
        parents,
        author_name,
        author_email,
        committer_name,
        committer_email,
        subject,
    ) = values
    parent_shas = parents.split()
    if len(parent_shas) != 1:
        raise RuntimeError("version bump must have exactly one parent")
    identity = (
        author_name,
        author_email,
        committer_name,
        committer_email,
        subject,
    )
    if identity != VERSION_BUMP_IDENTITY:
        raise RuntimeError("source commit is not an exact GitHub Actions version bump")
    changed = run_git(
        ["diff-tree", "--no-commit-id", "--name-status", "-r", sha],
        root,
    )
    paths = set()
    for line in changed.splitlines():
        fields = line.split("\t")
        if len(fields) != 2 or fields[0] != "M":
            raise RuntimeError("version bump may only modify existing files")
        paths.add(fields[1])
    allowed = {
        path
        for path in paths
        if path == ROOT_LOCKFILE
        or VERSION_CARGO_MANIFEST_RE.fullmatch(path)
        or VERSION_PLUGIN_MANIFEST_RE.fullmatch(path)
    }
    if paths != allowed or ROOT_LOCKFILE not in paths:
        raise RuntimeError("version bump changed files outside the version contract")
    return parent_shas[0], paths


def manifest_version_transition(
    root: Path,
    parent: str,
    sha: str,
    path: str,
    table: str,
) -> tuple[str, str]:
    before_text = file_at_commit(root, parent, path)
    after_text = file_at_commit(root, sha, path)
    if before_text is None or after_text is None:
        raise RuntimeError(f"version bump cannot read {path}")
    before = tomllib.loads(before_text)
    after = tomllib.loads(after_text)
    try:
        old = str(before[table]["version"])
        new = str(after[table]["version"])
        before[table]["version"] = new
    except (KeyError, TypeError) as error:
        raise RuntimeError(
            f"version bump cannot resolve {table}.version in {path}"
        ) from error
    parse_semver(old)
    parse_semver(new)
    if before != after or not version_greater(new, old):
        raise RuntimeError(
            f"version bump changed more than {table}.version in {path}"
        )
    return old, new


def lock_version_transitions(
    root: Path,
    parent: str,
    sha: str,
) -> dict[str, tuple[str, str]]:
    before_text = file_at_commit(root, parent, ROOT_LOCKFILE)
    after_text = file_at_commit(root, sha, ROOT_LOCKFILE)
    if before_text is None or after_text is None:
        raise RuntimeError("version bump cannot read Cargo.lock")
    before = tomllib.loads(before_text)
    after = tomllib.loads(after_text)
    before_packages = before.pop("package", [])
    after_packages = after.pop("package", [])
    if before != after or len(before_packages) != len(after_packages):
        raise RuntimeError("version bump changed Cargo.lock structure")
    transitions = {}
    for before_package, after_package in zip(
        before_packages,
        after_packages,
        strict=True,
    ):
        if before_package == after_package:
            continue
        normalized = dict(before_package)
        normalized["version"] = after_package.get("version")
        if normalized != after_package:
            raise RuntimeError(
                "version bump changed Cargo.lock beyond package versions"
            )
        name = str(after_package.get("name", ""))
        old = str(before_package.get("version", ""))
        new = str(after_package.get("version", ""))
        if not name or name in transitions:
            raise RuntimeError("version bump has ambiguous Cargo.lock package changes")
        transitions[name] = (old, new)
    return transitions


def verified_version_bump_parent(root: Path, sha: str) -> str:
    parent, paths = version_bump_commit(root, sha)
    cargo_paths = sorted(
        path for path in paths if VERSION_CARGO_MANIFEST_RE.fullmatch(path)
    )
    plugin_paths = sorted(
        path for path in paths if VERSION_PLUGIN_MANIFEST_RE.fullmatch(path)
    )
    if not cargo_paths:
        raise RuntimeError("version bump has no release-unit manifests")
    cargo_by_directory = {}
    cargo_by_package = {}
    for path in cargo_paths:
        transition = manifest_version_transition(
            root,
            parent,
            sha,
            path,
            "package",
        )
        data = toml_from_git(root, sha, path)
        package = str(data["package"]["name"]) if data else ""
        if not package or package in cargo_by_package:
            raise RuntimeError("version bump has ambiguous release-unit packages")
        cargo_by_directory[str(Path(path).parent)] = transition
        cargo_by_package[package] = transition
    expected_plugin_dirs = {
        directory
        for directory in cargo_by_directory
        if directory.startswith("plugins/")
    }
    actual_plugin_dirs = {str(Path(path).parent) for path in plugin_paths}
    if expected_plugin_dirs != actual_plugin_dirs:
        raise RuntimeError("version bump Cargo and plugin manifests do not match")
    for path in plugin_paths:
        directory = str(Path(path).parent)
        transition = manifest_version_transition(root, parent, sha, path, "plugin")
        if transition != cargo_by_directory[directory]:
            raise RuntimeError(f"version bump manifest versions differ in {directory}")
    if lock_version_transitions(root, parent, sha) != cargo_by_package:
        raise RuntimeError("version bump Cargo.lock versions do not match manifests")
    return parent


def predates_lanes(root: Path, sha: str) -> bool:
    run_git(["cat-file", "-e", f"{sha}^{{commit}}"], root)
    return file_at_commit(root, sha, LANE_WORKFLOW_PATH) is None


def version_at(root: Path, sha: str, manifest: str) -> str | None:
    data = toml_from_git(root, sha, manifest)
    return None if data is None else str(data.get("package", {}).get("version"))


def assigning_bump(root: Path, unit: ReleaseUnit) -> str | None:
    manifest = unit.cargo_manifest.relative_to(root).as_posix()
    log = run_git(["log", "--format=%H%x1f%P%x1f%s", "--", manifest], root)
    for line in log.splitlines():
        sha, parents, subject = line.split("\x1f", 2)
        parent = parents.split(" ")[0]
        if parent and version_at(root, parent, manifest) == version_at(root, sha, manifest):
            continue
        if subject != VERSION_BUMP_SUBJECT or predates_lanes(root, sha):
            return None
        return sha
    return None


def release_failed(sha: str, tag: str) -> bool:
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo:
        return False
    result = subprocess.run(
        [
            "gh",
            "api",
            "--paginate",
            f"repos/{repo}/commits/{sha}/statuses?per_page=100",
            "--jq",
            ".[] | [.context, .state, .created_at] | @tsv",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or f"could not read the statuses of {sha}")
    latest: dict[str, tuple[str, str]] = {}
    for line in result.stdout.splitlines():
        context, state, created = line.split("\t")
        if not context.startswith(f"{ATTESTATION_PREFIX}/{tag}/"):
            continue
        if context not in latest or created > latest[context][0]:
            latest[context] = (created, state)
    return any(state == "failure" for _, state in latest.values())


def changed_workspace_dependencies(before: dict, after: dict) -> frozenset[str]:
    before_deps = before.get("workspace", {}).get("dependencies", {})
    after_deps = after.get("workspace", {}).get("dependencies", {})
    keys = set(before_deps) | set(after_deps)
    return frozenset(key for key in keys if before_deps.get(key) != after_deps.get(key))


def root_manifest_impact(root: Path, sha: str) -> RootImpact:
    parent = parent_of_commit(root, sha)
    if parent is None:
        return RootImpact(affects_all=True, dependencies=frozenset())
    before = toml_from_git(root, parent, ROOT_MANIFEST)
    after = toml_from_git(root, sha, ROOT_MANIFEST)
    if before is None or after is None:
        return RootImpact(affects_all=True, dependencies=frozenset())

    for section in ROOT_MANIFEST_AFFECT_ALL_SECTIONS:
        if before.get(section) != after.get(section):
            return RootImpact(affects_all=True, dependencies=frozenset())

    before_workspace = before.get("workspace", {})
    after_workspace = after.get("workspace", {})
    for key in ROOT_WORKSPACE_AFFECT_ALL_FIELDS:
        if before_workspace.get(key) != after_workspace.get(key):
            return RootImpact(affects_all=True, dependencies=frozenset())

    unclassified_root_keys = (set(before) | set(after)) - {"workspace"} - ROOT_MANIFEST_AFFECT_ALL_SECTIONS
    if any(before.get(key) != after.get(key) for key in unclassified_root_keys):
        return RootImpact(affects_all=True, dependencies=frozenset())

    unclassified_workspace_keys = (
        set(before_workspace) | set(after_workspace)
    ) - ROOT_WORKSPACE_CLASSIFIED_FIELDS
    if any(
        before_workspace.get(key) != after_workspace.get(key)
        for key in unclassified_workspace_keys
    ):
        return RootImpact(affects_all=True, dependencies=frozenset())

    return RootImpact(
        affects_all=False,
        dependencies=changed_workspace_dependencies(before, after),
    )


def lock_package_state(text: str | None) -> dict[str, set[str]]:
    if text is None:
        return {}
    state: dict[str, set[str]] = {}
    for block in text.split("[[package]]")[1:]:
        name_match = re.search(r'(?m)^name = "([^"]+)"$', block)
        if not name_match:
            continue
        name = name_match.group(1)
        state.setdefault(name, set()).add(block.strip())
    return state


def changed_lock_packages(root: Path, sha: str) -> frozenset[str]:
    parent = parent_of_commit(root, sha)
    if parent is None:
        return frozenset()
    before = lock_package_state(file_at_commit(root, parent, ROOT_LOCKFILE))
    after = lock_package_state(file_at_commit(root, sha, ROOT_LOCKFILE))
    names = set(before) | set(after)
    return frozenset(name for name in names if before.get(name) != after.get(name))


def dependency_names_affect_plugin(
    dependency_names: frozenset[str],
    package_name: str,
    packages: dict[str, Package],
    closure_cache: dict[str, set[str]],
) -> bool:
    return any(
        package_uses_dependency(package_name, dependency, packages, closure_cache)
        for dependency in dependency_names
    )


def path_affects_all(
    root: Path, commit: Commit, path: str, root_manifest_cache: dict[str, RootImpact]
) -> bool:
    if path in GLOBAL_FILES_AFFECT_ALL or path.startswith(GLOBAL_PREFIXES_AFFECT_ALL):
        return True
    return (
        path == ROOT_MANIFEST
        and cached_per_commit(root_manifest_cache, root_manifest_impact, root, commit.sha).affects_all
    )


def path_dependencies(
    root: Path,
    commit: Commit,
    path: str,
    packages: dict[str, Package],
    root_manifest_cache: dict[str, RootImpact],
    lockfile_cache: dict[str, frozenset[str]],
) -> frozenset[str]:
    if path == ROOT_MANIFEST:
        return cached_per_commit(
            root_manifest_cache, root_manifest_impact, root, commit.sha
        ).dependencies
    if path == ROOT_LOCKFILE:
        return cached_per_commit(lockfile_cache, changed_lock_packages, root, commit.sha)
    owner = owning_package(path, packages)
    return frozenset() if owner is None else frozenset({owner})


def path_affects_plugin(
    root: Path,
    commit: Commit,
    path: str,
    package_name: str,
    packages: dict[str, Package],
    closure_cache: dict[str, set[str]],
    root_manifest_cache: dict[str, RootImpact],
    lockfile_cache: dict[str, frozenset[str]],
) -> bool:
    if path_affects_all(root, commit, path, root_manifest_cache):
        return True
    return dependency_names_affect_plugin(
        path_dependencies(root, commit, path, packages, root_manifest_cache, lockfile_cache),
        package_name,
        packages,
        closure_cache,
    )


def load_commits(root: Path, rev_range: str) -> list[Commit]:
    output = run_git(["log", "--format=%H%x1f%s%x1f%b%x1e", rev_range], root)
    commits: list[Commit] = []
    for raw in output.split("\x1e"):
        raw = raw.strip("\n")
        if not raw:
            continue
        parts = raw.split("\x1f", 2)
        if len(parts) == 2:
            sha, subject = parts
            body = ""
        else:
            sha, subject, body = parts
        commits.append(Commit(sha=sha.strip(), subject=subject.strip(), body=body.rstrip("\n")))
    return commits


def changed_paths_for_commit(root: Path, sha: str) -> list[str]:
    output = run_git(["diff-tree", "--root", "--no-commit-id", "--name-only", "-r", sha], root)
    return [line.strip() for line in output.splitlines() if line.strip()]


def last_tag(root: Path, prefix: str) -> str | None:
    return git_output(["describe", "--tags", "--abbrev=0", "--match", f"{prefix}[0-9]*"], root)


def tag_version(prefix: str, tag: str) -> str:
    value = tag.removeprefix(prefix)
    parse_semver(value)
    return value


def legacy_tag_prefix(plugin_id: str) -> str | None:
    if not plugin_id.startswith(PLUGIN_ID_PREFIX):
        return None
    return f"{LEGACY_PLUGIN_ID_PREFIX}{plugin_id[len(PLUGIN_ID_PREFIX):]}-v"


def existing_tags(root: Path, prefix: str) -> list[str]:
    output = run_git(["tag", "--list", f"{prefix}*"], root)
    return [line.strip() for line in output.splitlines() if line.strip()]


def highest_version_tag(tags: list[str], prefix: str) -> str | None:
    best: tuple[tuple[int, int, int], str] | None = None
    for tag in tags:
        if not tag.startswith(prefix):
            continue
        try:
            version = parse_semver(tag.removeprefix(prefix))
        except ValueError:
            continue
        if best is None or version > best[0]:
            best = (version, tag)
    return best[1] if best else None


def selection_short_name(value: str) -> str:
    for prefix in (PLUGIN_ID_PREFIX, LEGACY_PLUGIN_ID_PREFIX):
        if value.startswith(prefix):
            return value[len(prefix):]
    return value


def selection_matches(plugin_id: str, selected: str) -> bool:
    return plugin_id == selected or selection_short_name(plugin_id) == selection_short_name(
        selected
    )


def discover_plugins(root: Path, packages: dict[str, Package], selected: str | None) -> list[ReleaseUnit]:
    selected = selected.strip() if selected else None
    plugins: list[ReleaseUnit] = []
    seen_ids: set[str] = set()
    for directory in sorted((root / "plugins").iterdir()):
        cargo_manifest = directory / "Cargo.toml"
        plugin_manifest = directory / "plugin.toml"
        if not directory.is_dir() or not cargo_manifest.exists() or not plugin_manifest.exists():
            continue
        plugin_id = str(toml_at(plugin_manifest)["plugin"]["id"])
        if not PLUGIN_ID_RE.match(plugin_id):
            raise RuntimeError(f"Invalid plugin id in {plugin_manifest}: {plugin_id!r}")
        if plugin_id in seen_ids:
            raise RuntimeError(f"Duplicate plugin id {plugin_id!r} declared under plugins/")
        seen_ids.add(plugin_id)
        if selected is None and plugin_id in auto_excluded_plugin_ids():
            continue
        if selected is not None and not selection_matches(plugin_id, selected):
            continue
        package_name = str(toml_at(cargo_manifest)["package"]["name"])
        if package_name not in packages:
            raise RuntimeError(f"{package_name} is not a workspace package")
        plugins.append(
            ReleaseUnit(
                id=plugin_id,
                directory=directory,
                package_name=package_name,
                cargo_manifest=cargo_manifest,
                cargo_version=package_version(cargo_manifest),
                plugin_manifest=plugin_manifest,
                plugin_version=plugin_version(plugin_manifest),
            )
        )
    return plugins


def discover_host_units(
    root: Path, packages: dict[str, Package], selected: str | None
) -> list[ReleaseUnit]:
    selected = selected.strip() if selected else None
    units: list[ReleaseUnit] = []
    for unit_id, rel_dir in HOST_RELEASE_UNITS:
        directory = root / rel_dir
        cargo_manifest = directory / "Cargo.toml"
        if not cargo_manifest.exists():
            continue
        if selected is not None and not selection_matches(unit_id, selected):
            continue
        package_name = str(toml_at(cargo_manifest)["package"]["name"])
        if package_name not in packages:
            raise RuntimeError(f"{package_name} is not a workspace package")
        units.append(
            ReleaseUnit(
                id=unit_id,
                directory=directory,
                package_name=package_name,
                cargo_manifest=cargo_manifest,
                cargo_version=package_version(cargo_manifest),
            )
        )
    return units


def discover_release_units(
    root: Path, packages: dict[str, Package], selected: str | None
) -> list[ReleaseUnit]:
    units = discover_plugins(root, packages, selected) + discover_host_units(root, packages, selected)
    if selected and selected.strip() and not units:
        raise RuntimeError(f"Unknown release unit: {selected.strip()}")
    return units


def commit_touches_package(
    root: Path,
    commit: Commit,
    package_name: str,
    packages: dict[str, Package],
    changed_paths_cache: dict[str, list[str]],
) -> bool:
    paths = cached_per_commit(changed_paths_cache, changed_paths_for_commit, root, commit.sha)
    return any(owning_package(path, packages) == package_name for path in paths)


def member_scopes(packages: dict[str, Package]) -> dict[str, set[str]]:
    umbrellas = UMBRELLA_SCOPES | {package.rel_dir.partition("/")[0] for package in packages.values()}
    scopes: dict[str, set[str]] = {}
    for name, package in packages.items():
        family, _, base = package.rel_dir.partition("/")
        if not base or "/" in base:
            continue
        prefix = f"{family.removesuffix('s')}-"
        scope = base[len(prefix):] if base.startswith(prefix) and base != prefix else base
        tokens = {name, scope}
        if scope.startswith("qol-") and scope != "qol-":
            tokens.add(scope.removeprefix("qol-"))
        for token in tokens - umbrellas:
            scopes.setdefault(token, set()).add(name)
    return scopes


def release_scopes(
    root: Path, packages: dict[str, Package], closure_cache: dict[str, set[str]]
) -> dict[str, set[str]]:
    released: set[str] = set()
    for unit in discover_release_units(root, packages, None):
        released |= cached_dependency_closure(unit.package_name, packages, closure_cache)
    return {token: members & released for token, members in member_scopes(packages).items()}


def scope_packages(commit: Commit, scopes: dict[str, set[str]]) -> set[str] | None:
    match = SCOPE_RE.match(reverted_subject(commit.subject))
    tokens = [token.strip().lower() for token in match.group("scope").split(",")] if match else []
    if not tokens or any(token not in scopes for token in tokens):
        return None
    return set().union(*(scopes[token] for token in tokens)) or None


def commit_is_for_unit(
    root: Path,
    commit: Commit,
    unit: ReleaseUnit,
    packages: dict[str, Package],
    scopes: dict[str, set[str]],
    changed_paths_cache: dict[str, list[str]],
    closure_cache: dict[str, set[str]],
    root_manifest_cache: dict[str, RootImpact],
    lockfile_cache: dict[str, frozenset[str]],
) -> bool:
    named = scope_packages(commit, scopes)
    paths = cached_per_commit(changed_paths_cache, changed_paths_for_commit, root, commit.sha)
    if named is None or any(
        path_affects_all(root, commit, path, root_manifest_cache) for path in paths
    ):
        return True
    if named & cached_dependency_closure(unit.package_name, packages, closure_cache):
        return True
    if commit_touches_package(root, commit, unit.package_name, packages, changed_paths_cache):
        return True
    return any(
        package_uses_dependency(unit.package_name, name, packages, closure_cache)
        and not any(
            package_uses_dependency(member, name, packages, closure_cache) for member in named
        )
        for path in paths
        for name in path_dependencies(
            root, commit, path, packages, root_manifest_cache, lockfile_cache
        )
    )


def relevant_commits(
    root: Path,
    commits: list[Commit],
    unit: ReleaseUnit,
    packages: dict[str, Package],
    scopes: dict[str, set[str]],
    changed_paths_cache: dict[str, list[str]],
    closure_cache: dict[str, set[str]],
    root_manifest_cache: dict[str, RootImpact],
    lockfile_cache: dict[str, frozenset[str]],
) -> list[Commit]:
    relevant: list[Commit] = []
    for commit in commits:
        paths = cached_per_commit(changed_paths_cache, changed_paths_for_commit, root, commit.sha)
        if any(
            path_affects_plugin(
                root,
                commit,
                path,
                unit.package_name,
                packages,
                closure_cache,
                root_manifest_cache,
                lockfile_cache,
            )
            for path in paths
        ) and commit_is_for_unit(
            root,
            commit,
            unit,
            packages,
            scopes,
            changed_paths_cache,
            closure_cache,
            root_manifest_cache,
            lockfile_cache,
        ):
            relevant.append(commit)
    return relevant


def initial_release_plan(root: Path, unit: ReleaseUnit) -> ReleasePlan:
    version = unit.cargo_version
    legacy_prefix = legacy_tag_prefix(unit.id)
    if legacy_prefix is not None:
        legacy_tag = highest_version_tag(existing_tags(root, legacy_prefix), legacy_prefix)
        if legacy_tag is not None:
            legacy_version = tag_version(legacy_prefix, legacy_tag)
            if not version_greater(version, legacy_version):
                raise RuntimeError(
                    f"{unit.id} {version} must be greater than legacy tag {legacy_tag}; "
                    f"bump it above {legacy_version} before the first release under {unit.id}"
                )
    return ReleasePlan(
        unit=unit,
        old_version=version,
        new_version=version,
        tag=f"{unit.id}-v{version}",
        bump="initial",
        commit_count=0,
    )


def assert_manifest_parity(units: list[ReleaseUnit]) -> None:
    for unit in units:
        if unit.plugin_version is not None and unit.cargo_version != unit.plugin_version:
            raise RuntimeError(
                f"Manifest versions differ for {unit.id}: "
                f"cargo={unit.cargo_version} plugin={unit.plugin_version}"
            )


def check_manifest_parity(root: Path, selected: str | None) -> None:
    assert_manifest_parity(discover_release_units(root, load_packages(root), selected))


def compute_plans(
    root: Path,
    selected: str | None,
    failed: Callable[[str, str], bool] = lambda sha, tag: False,
) -> list[ReleasePlan]:
    packages = load_packages(root)
    units = discover_release_units(root, packages, selected)
    assert_manifest_parity(units)
    commits_by_range: dict[str, list[Commit]] = {}
    changed_paths_cache: dict[str, list[str]] = {}
    closure_cache: dict[str, set[str]] = {}
    root_manifest_cache: dict[str, RootImpact] = {}
    lockfile_cache: dict[str, frozenset[str]] = {}
    scopes = release_scopes(root, packages, closure_cache)
    plans: list[ReleasePlan] = []

    for unit in units:
        prefix = f"{unit.id}-v"
        tag = last_tag(root, prefix) or highest_version_tag(existing_tags(root, prefix), prefix)
        if tag is None:
            plans.append(initial_release_plan(root, unit))
            continue

        base_version = tag_version(prefix, tag)
        assigned = None
        if not (selected or "").strip() and version_greater(unit.cargo_version, base_version):
            assigned = assigning_bump(root, unit)
        rev_range = f"{assigned or tag}..HEAD"
        if run_git(["rev-list", rev_range, "--count"], root).strip() == "0":
            continue

        if rev_range not in commits_by_range:
            commits_by_range[rev_range] = load_commits(root, rev_range)
        commits = relevant_commits(
            root,
            commits_by_range[rev_range],
            unit,
            packages,
            scopes,
            changed_paths_cache,
            closure_cache,
            root_manifest_cache,
            lockfile_cache,
        )
        release_commits = [commit for commit in commits if is_releasable_commit(commit)]
        retryable = [commit for commit in commits if commit.subject != VERSION_BUMP_SUBJECT]
        if not release_commits and retryable:
            if assigned:
                attempted = assigned, f"{prefix}{unit.cargo_version}"
            else:
                attempted = run_git(["rev-parse", f"{tag}^{{commit}}"], root).strip(), tag
            if failed(*attempted):
                release_commits = retryable
        if not release_commits:
            continue

        bump = detect_bump(release_commits)
        next_version = next_available_version(
            increment_semver(base_version, bump),
            existing_tags(root, prefix),
            prefix,
        )
        if assigned and not version_greater(next_version, unit.cargo_version):
            next_version = next_available_version(
                increment_semver(unit.cargo_version, "patch"), existing_tags(root, prefix), prefix
            )
        elif version_greater(unit.cargo_version, next_version):
            next_version = next_available_version(unit.cargo_version, existing_tags(root, prefix), prefix)

        plans.append(
            ReleasePlan(
                unit=unit,
                old_version=unit.cargo_version,
                new_version=next_version,
                tag=f"{prefix}{next_version}",
                bump=bump,
                commit_count=len(release_commits),
            )
        )

    return plans


def apply_plans(root: Path, plans: list[ReleasePlan]) -> bool:
    changed = False
    lockfile = root / "Cargo.lock"
    for plan in plans:
        if plan.old_version == plan.new_version:
            continue
        update_table_version(plan.unit.cargo_manifest, "package", plan.new_version)
        if plan.unit.plugin_manifest is not None:
            update_table_version(plan.unit.plugin_manifest, "plugin", plan.new_version)
        update_lock_version(lockfile, plan.unit.package_name, plan.old_version, plan.new_version)
        changed = True
    return changed


def emit_github_output(path: str | None, values: dict[str, str]) -> None:
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        for key, value in values.items():
            handle.write(f"{key}={value}\n")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--plugin-id")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--tag-file")
    parser.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))
    parser.add_argument("--check-manifests", action="store_true")
    args = parser.parse_args()

    root = Path.cwd().resolve()
    if args.check_manifests:
        check_manifest_parity(root, args.plugin_id)
        print("Plugin manifest versions agree with their Cargo manifests")
        return 0

    plans = compute_plans(root, args.plugin_id, release_failed)
    manifest_changed = apply_plans(root, plans) if args.apply else False

    if args.tag_file:
        Path(args.tag_file).write_text("\n".join(plan.tag for plan in plans) + ("\n" if plans else ""))

    summary = ", ".join(
        f"{plan.unit.id} {plan.old_version}->{plan.new_version} ({plan.bump})"
        for plan in plans
    )
    emit_github_output(
        args.github_output,
        {
            "should_release": "true" if plans else "false",
            "manifest_changed": "true" if manifest_changed else "false",
            "tags": " ".join(plan.tag for plan in plans),
            "summary": summary,
        },
    )

    if plans:
        for plan in plans:
            print(
                f"{plan.unit.id}: {plan.old_version} -> {plan.new_version} "
                f"({plan.bump}, {plan.commit_count} commits, {plan.tag})"
            )
    else:
        print("No releases required")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(f"::error::{error}", file=sys.stderr)
        raise SystemExit(1)
