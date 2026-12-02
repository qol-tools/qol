import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "workspace_lints", Path(__file__).resolve().parents[1] / "workspace_lints.py"
)
wl = importlib.util.module_from_spec(_SPEC)
sys.modules["workspace_lints"] = wl
_SPEC.loader.exec_module(wl)

ROOT = """[workspace]
members = ["libs/*"]
exclude = ["libs/skipped"]

[workspace.lints.clippy]
dbg_macro = "deny"
print_stdout = "deny"
"""


def workspace(crates: dict) -> Path:
    root = Path(tempfile.mkdtemp())
    (root / "Cargo.toml").write_text(ROOT)
    for name, body in crates.items():
        crate = root / "libs" / name
        crate.mkdir(parents=True)
        (crate / "Cargo.toml").write_text(f'[package]\nname = "{name}"\n{body}')
    return root


class WorkspaceLintsTest(unittest.TestCase):
    def test_a_crate_that_inherits_the_workspace_lints_passes(self):
        root = workspace({"a": "[lints]\nworkspace = true\n"})
        self.assertEqual(wl.problems(root), [])

    def test_a_crate_with_its_own_tables_passes_when_it_is_at_least_as_strict(self):
        body = '[lints.rust]\nunsafe_code = "forbid"\n\n[lints.clippy]\ndbg_macro = "forbid"\nprint_stdout = { level = "deny", priority = 1 }\ntodo = "deny"\n'
        root = workspace({"a": body})
        self.assertEqual(wl.problems(root), [])

    def test_a_crate_table_that_drops_or_weakens_a_workspace_lint_is_named(self):
        root = workspace({"a": '[lints.clippy]\nprint_stdout = "warn"\n'})
        self.assertEqual(
            wl.problems(root),
            [
                "libs/a/Cargo.toml: [lints.clippy] dbg_macro must be at least 'deny' like [workspace.lints.clippy]",
                "libs/a/Cargo.toml: [lints.clippy] print_stdout must be at least 'deny' like [workspace.lints.clippy]",
            ],
        )

    def test_a_crate_without_any_lints_table_is_named(self):
        root = workspace({"a": ""})
        self.assertEqual(len(wl.problems(root)), 1)
        self.assertIn("libs/a/Cargo.toml: no [lints] table", wl.problems(root)[0])

    def test_excluded_folders_are_skipped(self):
        root = workspace({"skipped": ""})
        self.assertEqual(wl.problems(root), [])


if __name__ == "__main__":
    unittest.main()
