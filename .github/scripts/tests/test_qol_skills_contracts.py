import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "qol_skills_contracts", Path(__file__).resolve().parents[1] / "qol_skills_contracts.py"
)
qsc = importlib.util.module_from_spec(_SPEC)
sys.modules["qol_skills_contracts"] = qsc
_SPEC.loader.exec_module(qsc)


def write(root: Path, relative: str, text: str):
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def repos(lanes, agents, types, listed):
    monorepo, skills = Path(tempfile.mkdtemp()), Path(tempfile.mkdtemp())
    body = "".join(f'    "qol-code-review:{name}",\n' for name in lanes)
    write(monorepo, qsc.REVIEW_LANES, f"pub(super) const REVIEW_LANES: [&str; {len(lanes)}] = [\n{body}];\n")
    rows = "".join(f'  "{name}": {{ model: "opus" }},\n' for name in agents)
    write(skills, qsc.LANE_AGENTS, f"export const LANE_AGENTS = {{\n{rows}}};\n")
    write(monorepo, qsc.COMMIT_TYPES, f"QOL_TYPES='{'|'.join(types)}'\n")
    words = ", ".join(f"`{name}`" for name in listed)
    write(skills, qsc.COMMIT_SKILL, f"# Format\n\n- `type`: {words}\n- `scope` is optional\n")
    return monorepo, skills


class QolSkillsContractsTest(unittest.TestCase):
    def test_matching_lists_pass(self):
        monorepo, skills = repos(["a-reviewer", "review-verifier"], ["review-verifier", "a-reviewer"], ["feat", "fix"], ["fix", "feat"])
        self.assertEqual(qsc.problems(monorepo, skills), [])

    def test_a_lane_qol_code_review_added_is_named(self):
        monorepo, skills = repos(["a-reviewer"], ["a-reviewer", "b-reviewer"], ["feat"], ["feat"])
        problems = qsc.problems(monorepo, skills)
        self.assertEqual(len(problems), 1)
        self.assertIn("REVIEW_LANES lacks qol-code-review:b-reviewer", problems[0])

    def test_a_lane_qol_code_review_dropped_is_named(self):
        monorepo, skills = repos(["a-reviewer", "old-finder"], ["a-reviewer"], ["feat"], ["feat"])
        self.assertIn("names qol-code-review:old-finder", qsc.problems(monorepo, skills)[0])

    def test_commit_types_the_skill_misses_or_adds_are_named(self):
        monorepo, skills = repos(["a"], ["a"], ["feat", "revert"], ["feat", "wip"])
        problems = qsc.problems(monorepo, skills)
        self.assertEqual(len(problems), 2)
        self.assertIn("commit type revert is missing", problems[0])
        self.assertIn("lists commit type wip", problems[1])

    def test_an_unreadable_list_is_a_problem_not_a_pass(self):
        monorepo, skills = repos([], [], [], [])
        self.assertEqual(len(qsc.problems(monorepo, skills)), 2)


if __name__ == "__main__":
    unittest.main()
