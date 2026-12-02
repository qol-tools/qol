import sys
import tomllib
from pathlib import Path

LEVELS = {"allow": 0, "expect": 0, "warn": 1, "deny": 2, "forbid": 3}


def level_of(value):
    if isinstance(value, dict):
        value = value.get("level", "")
    return LEVELS.get(value, -1)


def members(root: Path, workspace: dict):
    excluded = {root / path for path in workspace.get("exclude", [])}
    for pattern in workspace.get("members", []):
        for crate in sorted(root.glob(pattern)):
            manifest = crate / "Cargo.toml"
            if crate in excluded or not manifest.is_file():
                continue
            yield manifest


def problems(root: Path):
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    workspace = manifest["workspace"]
    wanted = workspace.get("lints", {})
    found = []
    for path in members(root, workspace):
        relative = path.relative_to(root).as_posix()
        lints = tomllib.loads(path.read_text()).get("lints")
        if lints is None:
            found.append(f"{relative}: no [lints] table, so the workspace lints do not apply; add [lints] workspace = true")
            continue
        if lints.get("workspace") is True:
            continue
        for tool, table in wanted.items():
            own = lints.get(tool, {})
            for name, value in table.items():
                if level_of(own.get(name)) < level_of(value):
                    found.append(f"{relative}: [lints.{tool}] {name} must be at least {value!r} like [workspace.lints.{tool}]")
    return found


def main(argv):
    root = Path(argv[1]) if len(argv) > 1 else Path.cwd()
    found = problems(root)
    for problem in found:
        sys.stdout.write(f"::error file={problem.split(':', 1)[0]}::{problem}\n")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
