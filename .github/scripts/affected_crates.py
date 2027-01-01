#!/usr/bin/env python3
"""Resolve which workspace crates a diff affects, for selective CI.

Emits per-OS clippy/test argument strings to GITHUB_OUTPUT. The result is the
set of changed crates plus every crate that (transitively) depends on them, so a
shared-lib edit still rebuilds its dependents. A file a crate embeds with
include_str! or include_bytes! counts as a change to that crate, wherever the
file lives, and so does a file its build script reads, which the crate declares
as globs relative to itself under [package.metadata.qol] build-inputs. A file only
its tests read, declared the same way under test-inputs, runs that crate without
the crates that depend on it. Anything ambiguous - a global file changed, no
usable base, cargo metadata or the embedded file list unavailable - falls back to
the full workspace. The bias is always toward over-building, never toward
skipping something that should run.
"""
import fnmatch
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

GLOBAL_PREFIXES = (
    ".github/actions/",
    ".cargo/",
    "vendor/",
)
GLOBAL_FILES = {
    "Cargo.toml",
    "rust-toolchain.toml",
    "rust-toolchain",
    "clippy.toml",
    "rustfmt.toml",
    ".rustfmt.toml",
    ".gitattributes",
    ".gitmodules",
    ".config/hakari.toml",
    ".config/nextest.toml",
    ".github/workflows/ci.yml",
    ".github/workflows/platform-ci.yml",
    ".github/workflows/ci-linux.yml",
    ".github/workflows/ci-macos.yml",
    ".github/workflows/ci-windows.yml",
    ".github/scripts/platforms.py",
    ".github/scripts/affected_crates.py",
    ".github/scripts/cleanup_cgroup_journal.py",
}
REPO_ROOT = Path(__file__).resolve().parents[2]
# include_str!/include_bytes! of a literal path, or of a concat! that starts
# with a literal or with CARGO_MANIFEST_DIR and a literal. A concat! literal is
# only the start of the path, so it matches every file under it. OUT_DIR paths
# are build outputs, not repository files.
EMBED = re.compile(
    r'include_(?:str|bytes)!\s*\(\s*(?:"(?P<path>[^"]+)"|concat!\s*\(\s*'
    r'(?P<manifest>env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*)?"(?P<prefix>[^"]+)")'
)
REGISTRY_TOOL = "qol-plugin-registry"
WORKTREE_HEAD = "WORKTREE"


def plugin_platforms():
    for manifest in sorted(REPO_ROOT.glob("plugins/*/plugin.toml")):
        declared = tomllib.loads(manifest.read_text())
        platforms = declared.get("plugin", {}).get("platforms", ["linux"])
        tested = declared.get("build", {}).get("test_platforms", [])
        name = tomllib.loads((manifest.parent / "Cargo.toml").read_text())["package"]["name"]
        yield name, [*platforms, *tested]


def platform_sets():
    ubuntu, macos = set(), set()
    for name, platforms in plugin_platforms():
        if "linux" not in platforms:
            ubuntu.add(name)
        if "macos" not in platforms:
            macos.add(name)
    return ubuntu, macos


def windows_excludes():
    return {name for name, platforms in plugin_platforms() if "windows" not in platforms}


def package_features():
    features = {}
    for manifest in sorted(REPO_ROOT.glob("plugins/*/plugin.toml")):
        declared = tomllib.loads(manifest.read_text()).get("build", {}).get("features", [])
        if not declared:
            continue
        name = tomllib.loads((manifest.parent / "Cargo.toml").read_text())["package"]["name"]
        features[name] = [f"{name}/{feature}" for feature in declared]
    return features


UBUNTU_EXCLUDE, MACOS_EXCLUDE = platform_sets()
WINDOWS_EXCLUDE = windows_excludes()
PACKAGE_FEATURES = package_features()


def exclude_flags(names):
    return "".join(f" --exclude {name}" for name in sorted(names))


def feature_flags(packages):
    return "".join(
        f" --features {feature}"
        for package, declared in sorted(PACKAGE_FEATURES.items())
        if package in packages
        for feature in declared
    )


def workspace_feature_flags(excluded):
    return feature_flags(set(PACKAGE_FEATURES) - set(excluded))


def run(cmd):
    return subprocess.run(cmd, capture_output=True, text=True)


def emit(outputs):
    text = "".join(
        f"{key}={json.dumps(value) if isinstance(value, bool) else value}\n"
        for key, value in outputs.items()
    )
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a") as handle:
            handle.write(text)
    json_path = os.environ.get("QOL_AFFECTED_OUTPUT")
    if json_path:
        Path(json_path).write_text(json.dumps(outputs, indent=2, sort_keys=True) + "\n")
    sys.stderr.write(text)


def full_workspace(reason):
    sys.stderr.write(f"[affected] full workspace: {reason}\n")
    emit(
        {
            "full": True,
            "lint_skip": False,
            "registry_tool_skip": False,
            "ubuntu_clippy": f"--workspace{exclude_flags(UBUNTU_EXCLUDE)} --all-targets{workspace_feature_flags(UBUNTU_EXCLUDE)}",
            "ubuntu_build": f"--workspace{exclude_flags(UBUNTU_EXCLUDE)}{workspace_feature_flags(UBUNTU_EXCLUDE)}",
            "ubuntu_test": f"--workspace{exclude_flags(UBUNTU_EXCLUDE)}{workspace_feature_flags(UBUNTU_EXCLUDE)}",
            "ubuntu_doctest": True,
            "ubuntu_skip": False,
            "tray_dev": "qol-tray" not in UBUNTU_EXCLUDE,
            "macos_clippy": f"--workspace{exclude_flags(MACOS_EXCLUDE)} --all-targets{workspace_feature_flags(MACOS_EXCLUDE)}",
            "macos_build": f"--workspace{exclude_flags(MACOS_EXCLUDE)}{workspace_feature_flags(MACOS_EXCLUDE)}",
            "macos_test": f"--workspace{exclude_flags(MACOS_EXCLUDE)}{workspace_feature_flags(MACOS_EXCLUDE)}",
            "macos_doctest": True,
            "macos_skip": False,
            "windows_clippy": f"--workspace{exclude_flags(WINDOWS_EXCLUDE)} --all-targets{workspace_feature_flags(WINDOWS_EXCLUDE)}",
            "windows_build": f"--workspace{exclude_flags(WINDOWS_EXCLUDE)}{workspace_feature_flags(WINDOWS_EXCLUDE)}",
            "windows_test": f"--workspace{exclude_flags(WINDOWS_EXCLUDE)}{workspace_feature_flags(WINDOWS_EXCLUDE)}",
            "windows_doctest": True,
            "windows_skip": False,
        }
    )


def skip_all(reason):
    sys.stderr.write(f"[affected] nothing to build: {reason}\n")
    emit(
        {
            "full": False,
            "crates": "",
            "lint_skip": True,
            "registry_tool_skip": True,
            "ubuntu_clippy": "",
            "ubuntu_build": "",
            "ubuntu_test": "",
            "ubuntu_doctest": False,
            "ubuntu_skip": True,
            "tray_dev": False,
            "macos_clippy": "",
            "macos_build": "",
            "macos_test": "",
            "macos_doctest": False,
            "macos_skip": True,
            "windows_clippy": "",
            "windows_build": "",
            "windows_test": "",
            "windows_doctest": False,
            "windows_skip": True,
        }
    )


def changed_files(base, head):
    diff_args = ["git", "diff", "--name-only", "--no-renames", base]
    if head != WORKTREE_HEAD:
        diff_args.append(head)
    diff = run(diff_args)
    if diff.returncode == 0:
        return with_untracked(diff.stdout.splitlines(), head)
    run(["git", "fetch", "--no-tags", "--depth=50", "origin", base])
    diff = run(diff_args)
    if diff.returncode != 0:
        return None
    return with_untracked(diff.stdout.splitlines(), head)


def with_untracked(files, head):
    if head != WORKTREE_HEAD:
        return files
    untracked = run(["git", "ls-files", "--others", "--exclude-standard"])
    if untracked.returncode != 0:
        return None
    return sorted(set(files) | set(untracked.stdout.splitlines()))


def manifest_dir(path):
    for parent in Path(path).parents:
        if (REPO_ROOT / parent / "Cargo.toml").is_file():
            return parent.as_posix()
    return None


# Each embed is (target, whether the target is only a path prefix, the source
# file that embeds it). A source can embed a file outside its own crate, so the
# embedding crate rebuilds when that file changes.
def embedded_files():
    found = run([
        "git", "-C", str(REPO_ROOT), "grep", "-l", "--untracked", "-E",
        r"include_(str|bytes)!", "--", "*.rs",
    ])
    if found.returncode not in (0, 1):
        return None
    embeds = []
    for source in found.stdout.splitlines():
        try:
            text = (REPO_ROOT / source).read_text()
        except (OSError, UnicodeDecodeError):
            return None
        for match in EMBED.finditer(text):
            if match["path"]:
                base, target, prefix = os.path.dirname(source), match["path"], False
            elif match["manifest"]:
                base, target, prefix = manifest_dir(source), match["prefix"].lstrip("/"), True
            else:
                base, target, prefix = os.path.dirname(source), match["prefix"], True
            if base is not None:
                embeds.append((os.path.normpath(os.path.join(base, target)), prefix, source))
    return embeds


def embedding_sources(path, embeds):
    return [
        source
        for target, prefix, source in embeds
        if path == target or (prefix and (target == "." or path.startswith(target)))
    ]


def lock_entries(text):
    return {
        (entry.get("name"), entry.get("version")): entry
        for entry in tomllib.loads(text).get("package", [])
    }


def lock_changed_packages(base, head):
    base_text = run(["git", "show", f"{base}:Cargo.lock"])
    if base_text.returncode != 0:
        return None
    if head == WORKTREE_HEAD:
        try:
            head_body = Path("Cargo.lock").read_text()
        except OSError:
            return None
    else:
        head_text = run(["git", "show", f"{head}:Cargo.lock"])
        if head_text.returncode != 0:
            return None
        head_body = head_text.stdout
    try:
        before = lock_entries(base_text.stdout)
        after = lock_entries(head_body)
    except tomllib.TOMLDecodeError:
        return None
    return {
        key[0]
        for key in set(before) | set(after)
        if before.get(key) != after.get(key)
        and (key in after or "source" in before[key])
    }


def workspace_graph():
    meta = run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
    )
    if meta.returncode != 0:
        return None
    data = json.loads(meta.stdout)
    root = data.get("workspace_root", os.getcwd())
    members = set(data["workspace_members"])
    pkgs = {}
    for pkg in data["packages"]:
        if pkg["id"] not in members:
            continue
        rel = os.path.relpath(os.path.dirname(pkg["manifest_path"]), root)
        rel = "" if rel == "." else rel.replace(os.sep, "/")
        pkgs[pkg["name"]] = {
            "dir": rel,
            "deps": set(),
            "doctest": any(target["doctest"] for target in pkg["targets"]),
            "build_inputs": declared_inputs(pkg, rel, "build-inputs"),
            "test_inputs": declared_inputs(pkg, rel, "test-inputs"),
        }
    names = set(pkgs)
    for pkg in data["packages"]:
        if pkg["name"] not in pkgs:
            continue
        for dep in pkg.get("dependencies", []):
            if dep["name"] in names and dep["name"] != pkg["name"]:
                pkgs[pkg["name"]]["deps"].add(dep["name"])
    return pkgs


def declared_inputs(pkg, directory, key):
    declared = ((pkg.get("metadata") or {}).get("qol") or {}).get(key, [])
    return [
        os.path.normpath(os.path.join(directory, pattern)).replace(os.sep, "/")
        for pattern in declared
    ]


def input_readers(path, pkgs, field):
    return [
        name
        for name, info in pkgs.items()
        if any(fnmatch.fnmatchcase(path, pattern) for pattern in info.get(field, ()))
    ]


def owning_package(path, pkgs):
    best, best_len = None, -1
    for name, info in pkgs.items():
        directory = info["dir"]
        if not directory:
            continue
        if path.startswith(directory + "/") and len(directory) > best_len:
            best, best_len = name, len(directory)
    return best


def dependents_closure(seeds, pkgs):
    reverse = {name: set() for name in pkgs}
    for name, info in pkgs.items():
        for dep in info["deps"]:
            if dep in reverse:
                reverse[dep].add(name)
    affected, stack = set(), list(seeds)
    while stack:
        current = stack.pop()
        if current in affected:
            continue
        affected.add(current)
        stack.extend(reverse.get(current, ()))
    return affected


def args(packages, all_targets):
    flags = " ".join(f"-p {pkg}" for pkg in packages)
    if all_targets:
        flags = f"{flags} --all-targets"
    return f"{flags}{feature_flags(packages)}"


def affected_outputs(affected, pkgs, test_only=()):
    macos = sorted(a for a in affected if a not in MACOS_EXCLUDE)
    ubuntu = sorted(a for a in affected if a not in UBUNTU_EXCLUDE)
    windows = sorted(a for a in affected if a not in WINDOWS_EXCLUDE)
    return {
        "full": False,
        "crates": " ".join(sorted(affected)),
        "test_only": " ".join(sorted(test_only)),
        # The ubuntu runner also runs the workspace-wide format, workspace-hack
        # and lockfile gates, so it runs them when any runner has work.
        "lint_skip": not (ubuntu or macos or windows),
        "registry_tool_skip": REGISTRY_TOOL not in affected,
        "ubuntu_clippy": args(ubuntu, True),
        "ubuntu_build": args(ubuntu, False),
        "ubuntu_test": args(ubuntu, False),
        "ubuntu_doctest": any(pkgs[name]["doctest"] for name in ubuntu),
        "ubuntu_skip": not ubuntu,
        "tray_dev": "qol-tray" in ubuntu,
        "macos_clippy": args(macos, True),
        "macos_build": args(macos, False),
        "macos_test": args(macos, False),
        "macos_doctest": any(pkgs[name]["doctest"] for name in macos),
        "macos_skip": not macos,
        "windows_clippy": args(windows, True),
        "windows_build": args(windows, False),
        "windows_test": args(windows, False),
        "windows_doctest": any(pkgs[name]["doctest"] for name in windows),
        "windows_skip": not windows,
    }


def main():
    base = os.environ.get("BASE_SHA", "").strip()
    head = os.environ.get("HEAD_SHA", "").strip() or "HEAD"
    if not base or set(base) == {"0"}:
        return full_workspace("no usable base sha")

    files = changed_files(base, head)
    if files is None:
        return full_workspace("cannot diff against base")
    files = [f for f in files if f.strip()]
    if not files:
        return skip_all("empty diff")
    embeds = embedded_files()
    if embeds is None:
        return full_workspace("cannot list the files the sources embed")
    embedders = {f: embedding_sources(f, embeds) for f in files}
    files = [f for f in files if not f.endswith(".md") or embedders[f]]
    if not files:
        return skip_all("markdown-only diff")

    lock_changed = False
    for path in files:
        if path == "Cargo.lock":
            lock_changed = True
            continue
        if path in GLOBAL_FILES or any(path.startswith(p) for p in GLOBAL_PREFIXES):
            return full_workspace(f"global file changed: {path}")

    pkgs = workspace_graph()
    if not pkgs:
        return full_workspace("cargo metadata unavailable")

    lock_seeds = set()
    if lock_changed:
        lock_seeds = lock_changed_packages(base, head)
        if lock_seeds is None:
            return full_workspace("Cargo.lock diff unreadable")
        foreign = lock_seeds - set(pkgs)
        if foreign:
            return full_workspace(
                f"Cargo.lock changed a non-workspace package: {sorted(foreign)[0]}"
            )

    owners = [owning_package(f, pkgs) for f in files]
    owners += [owning_package(source, pkgs) for f in files for source in embedders[f]]
    owners += [reader for f in files for reader in input_readers(f, pkgs, "build_inputs")]
    seeds ={owner for owner in owners if owner} | lock_seeds
    testers = {reader for f in files for reader in input_readers(f, pkgs, "test_inputs")}
    if not seeds and not testers:
        return skip_all("no crate-owning changes (docs/non-build files only)")

    affected = dependents_closure(seeds, pkgs)
    test_only = testers - affected
    sys.stderr.write(
        f"[affected] changed={sorted(seeds)} affected={sorted(affected)} test_only={sorted(test_only)}\n"
    )
    emit(affected_outputs(affected | test_only, pkgs, test_only))


if __name__ == "__main__":
    main()
