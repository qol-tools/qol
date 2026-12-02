import re
import sys
from pathlib import Path

REVIEW_LANES = "libs/sessions-engine/src/switchboard/agents.rs"
LANE_AGENTS = "plugins/qol-code-review/src/lenses.mjs"
COMMIT_TYPES = ".githooks/commit-msg-lib.sh"
COMMIT_SKILL = "plugins/qol-workflow/skills/commit/SKILL.md"


def review_lanes(monorepo: Path):
    source = (monorepo / REVIEW_LANES).read_text()
    block = re.search(r"const REVIEW_LANES: \[&str; \d+\] = \[(.*?)\];", source, re.S)
    return set(re.findall(r'"qol-code-review:([a-z-]+)"', block.group(1))) if block else set()


def lane_agents(skills: Path):
    source = (skills / LANE_AGENTS).read_text()
    block = re.search(r"export const LANE_AGENTS = \{(.*?)\n\};", source, re.S)
    return set(re.findall(r'^\s*"([a-z-]+)":', block.group(1), re.M)) if block else set()


def commit_types(monorepo: Path):
    match = re.search(r"^QOL_TYPES='([^']+)'", (monorepo / COMMIT_TYPES).read_text(), re.M)
    return set(match.group(1).split("|")) if match else set()


def skill_types(skills: Path):
    match = re.search(r"^- `type`: (.+)$", (skills / COMMIT_SKILL).read_text(), re.M)
    return set(re.findall(r"`([a-z]+)`", match.group(1))) if match else set()


def problems(monorepo: Path, skills: Path):
    found = []
    lanes, agents = review_lanes(monorepo), lane_agents(skills)
    if not lanes or not agents:
        found.append(f"{REVIEW_LANES}: could not read REVIEW_LANES or qol-skills {LANE_AGENTS} LANE_AGENTS")
    for name in sorted(agents - lanes):
        found.append(f"{REVIEW_LANES}: REVIEW_LANES lacks qol-code-review:{name}, which qol-code-review starts as a lane, so a switchboard fork cannot start it")
    for name in sorted(lanes - agents):
        found.append(f"{REVIEW_LANES}: REVIEW_LANES names qol-code-review:{name}, which qol-skills {LANE_AGENTS} no longer has")
    types, listed = commit_types(monorepo), skill_types(skills)
    if not types or not listed:
        found.append(f"{COMMIT_TYPES}: could not read QOL_TYPES or the type line of qol-skills {COMMIT_SKILL}")
    for name in sorted(types - listed):
        found.append(f"{COMMIT_TYPES}: commit type {name} is missing from qol-skills {COMMIT_SKILL}")
    for name in sorted(listed - types):
        found.append(f"{COMMIT_TYPES}: qol-skills {COMMIT_SKILL} lists commit type {name}, which the commit-msg hook refuses")
    return found


def main(argv):
    if len(argv) != 3:
        sys.stderr.write("usage: qol_skills_contracts.py <monorepo> <qol-skills>\n")
        return 2
    found = problems(Path(argv[1]), Path(argv[2]))
    for problem in found:
        sys.stdout.write(f"::error file={problem.split(':', 1)[0]}::{problem}\n")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
