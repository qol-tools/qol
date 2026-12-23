import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

_SPEC = importlib.util.spec_from_file_location(
    "affected_crates", Path(__file__).resolve().parents[1] / "affected_crates.py"
)
ac = importlib.util.module_from_spec(_SPEC)
sys.modules["affected_crates"] = ac
_SPEC.loader.exec_module(ac)


class PlatformExcludeDerivation(unittest.TestCase):
    def test_excludes_derived_from_plugin_platforms(self):
        ubuntu, macos = ac.platform_sets()
        cases = [
            ("qol-keyremap", ubuntu, True),
            ("qol-removeapp", ubuntu, False),
            ("qol-os-themes", ubuntu, False),
            ("qol-os-themes", macos, True),
            ("qol-keyremap", macos, False),
            ("qol-alt-tab", ubuntu, False),
            ("qol-alt-tab", macos, False),
            ("qol-explorer", ubuntu, False),
            ("qol-explorer", macos, False),
        ]
        for package, excluded, expected in cases:
            self.assertEqual(
                package in excluded, expected, f"{package} in {sorted(excluded)}"
            )

    def test_declared_platforms_decide_each_platform_set(self):
        cases = [
            ("qol-all", '["linux", "macos", "windows"]', (False, False)),
            ("qol-unix", '["linux", "macos"]', (False, False)),
            ("qol-mac-win", '["macos", "windows"]', (True, False)),
            ("qol-linux-win", '["linux", "windows"]', (False, True)),
            ("qol-undeclared", None, (False, True)),
        ]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for package, platforms, _ in cases:
                plugin = root / "plugins" / package
                plugin.mkdir(parents=True)
                declared = f"platforms = {platforms}\n" if platforms else ""
                (plugin / "plugin.toml").write_text(f"[plugin]\n{declared}")
                (plugin / "Cargo.toml").write_text(f'[package]\nname = "{package}"\n')
            with patch.object(ac, "REPO_ROOT", root):
                ubuntu, macos = ac.platform_sets()
        for package, _, (no_ubuntu, no_macos) in cases:
            self.assertEqual(
                (package in ubuntu, package in macos),
                (no_ubuntu, no_macos),
                package,
            )

    def test_windows_excludes_plugins_that_do_not_list_windows(self):
        cases = [
            ("qol-all", '["linux", "macos", "windows"]', False),
            ("qol-unix", '["linux", "macos"]', True),
            ("qol-mac-win", '["macos", "windows"]', False),
            ("qol-undeclared", None, True),
        ]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for package, platforms, _ in cases:
                plugin = root / "plugins" / package
                plugin.mkdir(parents=True)
                declared = f"platforms = {platforms}\n" if platforms else ""
                (plugin / "plugin.toml").write_text(f"[plugin]\n{declared}")
                (plugin / "Cargo.toml").write_text(f'[package]\nname = "{package}"\n')
            with patch.object(ac, "REPO_ROOT", root):
                excluded = ac.windows_excludes()
        for package, _, expected in cases:
            self.assertEqual(package in excluded, expected, package)

    def test_build_test_platforms_join_the_declared_platforms(self):
        cases = [
            ("qol-tested", '["linux"]', '["macos", "windows"]', (False, False, False)),
            ("qol-mac-tested", '["linux"]', '["macos"]', (False, False, True)),
            ("qol-linux-only", '["linux"]', None, (False, True, True)),
            ("qol-undeclared-tested", None, '["windows"]', (False, True, False)),
        ]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for package, platforms, tested, _ in cases:
                plugin = root / "plugins" / package
                plugin.mkdir(parents=True)
                declared = f"platforms = {platforms}\n" if platforms else ""
                build = f"\n[build]\ntest_platforms = {tested}\n" if tested else ""
                (plugin / "plugin.toml").write_text(f"[plugin]\n{declared}{build}")
                (plugin / "Cargo.toml").write_text(f'[package]\nname = "{package}"\n')
            with patch.object(ac, "REPO_ROOT", root):
                ubuntu, macos = ac.platform_sets()
                windows = ac.windows_excludes()
        for package, _, _, expected in cases:
            self.assertEqual(
                (package in ubuntu, package in macos, package in windows),
                expected,
                package,
            )

    def test_exclude_flags_sorted_and_spaced(self):
        self.assertEqual(ac.exclude_flags(set()), "")
        self.assertEqual(
            ac.exclude_flags({"b", "a"}), " --exclude a --exclude b"
        )


class LocalPlannerContract(unittest.TestCase):
    @patch.object(ac, "run")
    def test_worktree_diff_includes_untracked_files(self, run):
        run.side_effect = [
            subprocess.CompletedProcess([], 0, "tools/cli/src/main.rs\n", ""),
            subprocess.CompletedProcess([], 0, "new-file.txt\n", ""),
        ]

        self.assertEqual(
            ac.changed_files("base", ac.WORKTREE_HEAD),
            ["new-file.txt", "tools/cli/src/main.rs"],
        )
        self.assertEqual(
            run.call_args_list[0].args[0],
            ["git", "diff", "--name-only", "--no-renames", "base"],
        )

    def test_a_renamed_file_is_listed_under_both_names(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            git = ["git", "-C", directory, "-c", "user.name=t", "-c", "user.email=t@t"]
            subprocess.run(["git", "init", "--quiet", directory], check=True)
            (root / "flows").mkdir()
            (root / "flows/a.toml").write_text("name = 'a'\n" * 20)
            subprocess.run([*git, "add", "-A"], check=True)
            subprocess.run([*git, "commit", "--quiet", "-m", "base"], check=True)
            subprocess.run([*git, "mv", "flows/a.toml", "flows/b.toml"], check=True)
            subprocess.run([*git, "commit", "--quiet", "-m", "rename"], check=True)
            with patch.object(ac, "run", lambda args: subprocess.run(["git", "-C", directory, *args[1:]], capture_output=True, text=True)):
                self.assertEqual(sorted(ac.changed_files("HEAD~1", "HEAD")), ["flows/a.toml", "flows/b.toml"])

    def test_emit_writes_structured_local_output(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "affected.json"
            github_output = Path(directory) / "github-output"
            with patch.dict(
                os.environ,
                {
                    "GITHUB_OUTPUT": str(github_output),
                    "QOL_AFFECTED_OUTPUT": str(output),
                },
                clear=True,
            ):
                ac.emit(
                    {
                        "full": False,
                        "ubuntu_build": "",
                        "ubuntu_skip": True,
                        "ubuntu_test": "",
                        "macos_build": "",
                        "lint_skip": False,
                        "registry_tool_skip": True,
                    }
                )

            self.assertEqual(
                json.loads(output.read_text()),
                {
                    "full": False,
                    "macos_build": "",
                    "ubuntu_build": "",
                    "ubuntu_skip": True,
                    "ubuntu_test": "",
                    "lint_skip": False,
                    "registry_tool_skip": True,
                },
            )
            self.assertEqual(
                github_output.read_text(),
                "full=false\nubuntu_build=\nubuntu_skip=true\nubuntu_test=\n"
                "macos_build=\n"
                "lint_skip=false\nregistry_tool_skip=true\n",
            )

    def test_terminal_plans_set_windows_targets(self):
        cases = [(ac.full_workspace, True), (ac.skip_all, False)]
        for planner, expected in cases:
            with self.subTest(planner=planner.__name__):
                with patch.object(ac, "emit") as emit:
                    planner("test")

                    self.assertIs(emit.call_args.args[0]["full"], expected)
                    self.assertIs(emit.call_args.args[0]["ubuntu_doctest"], expected)
                    self.assertIs(emit.call_args.args[0]["macos_doctest"], expected)
                    self.assertIs(emit.call_args.args[0]["lint_skip"], not expected)
                    self.assertIs(emit.call_args.args[0]["registry_tool_skip"], not expected)
                    self.assertIs(emit.call_args.args[0]["tray_dev"], expected)
                    self.assertIs(
                        emit.call_args.args[0]["windows_doctest"], expected
                    )
                    self.assertIs(
                        emit.call_args.args[0]["windows_skip"], not expected
                    )
                    for key in ["windows_clippy", "windows_build", "windows_test"]:
                        self.assertEqual(
                            bool(emit.call_args.args[0][key]), expected, key
                        )
                    self.assertIs(
                        emit.call_args.args[0]["ubuntu_skip"], not expected
                    )
                    build_args = emit.call_args.args[0]["ubuntu_build"]
                    self.assertEqual(bool(build_args), expected)
                    self.assertIs(
                        emit.call_args.args[0]["macos_skip"], not expected
                    )

    @patch.object(ac, "full_workspace")
    @patch.object(ac, "changed_files")
    def test_global_change_uses_full_workspace(self, changed_files, full_workspace):
        for path in [
            ".github/workflows/ci.yml",
            ".github/actions/rust-setup/action.yml",
            ".github/scripts/affected_crates.py",
            ".github/scripts/cleanup_cgroup_journal.py",
            ".gitattributes",
            ".gitmodules",
            ".config/hakari.toml",
            "vendor/gpui/src/window.rs",
            "vendor/ravif/src/lib.rs",
        ]:
            with self.subTest(path=path):
                changed_files.return_value = [path]
                full_workspace.reset_mock()
                with patch.dict(
                    os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}
                ):
                    ac.main()

                full_workspace.assert_called_once_with(f"global file changed: {path}")

    @patch.object(ac, "skip_all")
    @patch.object(ac, "full_workspace")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_non_gate_github_and_markdown_changes_skip_all(
        self, changed_files, graph, full_workspace, skip_all
    ):
        graph.return_value = {
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": True},
        }
        for path in [
            ".github/workflows/codeql.yml",
            ".github/scripts/plugin_version.py",
            "vendor/gpui/MODIFICATIONS.md",
            "README.md",
        ]:
            with self.subTest(path=path):
                changed_files.return_value = [path]
                full_workspace.reset_mock()
                skip_all.reset_mock()
                with patch.dict(
                    os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}
                ):
                    ac.main()

                full_workspace.assert_not_called()
                skip_all.assert_called_once()

    @patch.object(ac, "emit")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_markdown_beside_crate_change_seeds_only_the_crate(
        self, changed_files, graph, emit
    ):
        changed_files.return_value = [
            "vendor/gpui/MODIFICATIONS.md",
            "plugins/alt-tab/README.md",
            "plugins/alt-tab/src/lib.rs",
        ]
        graph.return_value = {
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": True},
            "unrelated": {"dir": "libs/unrelated", "deps": set(), "doctest": True},
        }
        with patch.object(ac, "UBUNTU_EXCLUDE", set()), patch.dict(
            os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}
        ):
            ac.main()

        self.assertIs(emit.call_args.args[0]["full"], False)
        self.assertEqual(
            emit.call_args.args[0]["ubuntu_test"],
            ac.args(["qol-alt-tab"], False),
        )

    def test_markdown_a_source_file_embeds_is_found(self):
        targets = {target for target, _, _ in ac.embedded_files()}
        self.assertIn("vendor/gpui/README.md", targets)
        self.assertNotIn("vendor/gpui/MODIFICATIONS.md", targets)

    def test_every_include_form_resolves_to_the_file_it_embeds(self):
        source = "crates/a/src/lib.rs"
        cases = [
            ('include_str!("../../../flows/env.toml")', ("flows/env.toml", False)),
            ('include_str!(\n    "../data/x.txt"\n)', ("crates/a/data/x.txt", False)),
            ('#![doc = include_str!("../README.md")]', ("crates/a/README.md", False)),
            (
                'include_bytes!(concat!(\n    env!("CARGO_MANIFEST_DIR"),\n    "/shell/ext.js"\n))',
                ("crates/a/shell/ext.js", True),
            ),
            ('include_bytes!(concat!("../assets/icon-", $size, ".png"))', ("crates/a/assets/icon-", True)),
            ('include_str!(concat!("../../../", $name))', (".", True)),
            ('include_bytes!(concat!(env!("OUT_DIR"), "/generated.bin"))', None),
        ]
        for text, expected in cases:
            with self.subTest(text=text), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / "crates/a/src").mkdir(parents=True)
                (root / "crates/a/Cargo.toml").write_text('[package]\nname = "a"\n')
                (root / source).write_text(f"const X: &[u8] = {text};\n")
                subprocess.run(["git", "init", "--quiet", str(root)], check=True)
                with patch.object(ac, "REPO_ROOT", root):
                    embeds = ac.embedded_files()
                self.assertEqual(embeds, [(*expected, source)] if expected else [])

    def test_a_prefix_at_the_repository_root_matches_every_path(self):
        embeds = [(".", True, "crates/a/src/x.rs"), ("crates/b/assets", True, "crates/b/src/y.rs")]
        self.assertEqual(ac.embedding_sources("flows/x.toml", embeds), ["crates/a/src/x.rs"])
        self.assertEqual(
            ac.embedding_sources("crates/b/assets/z.png", embeds), ["crates/a/src/x.rs", "crates/b/src/y.rs"]
        )

    @patch.object(ac, "embedded_files")
    @patch.object(ac, "emit")
    @patch.object(ac, "skip_all")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_a_file_another_crate_embeds_seeds_that_crate(
        self, changed_files, graph, skip_all, emit, embedded_files
    ):
        graph.return_value = {
            "qol-plugin-api": {"dir": "libs/plugin-api", "deps": set(), "doctest": False},
            "qol-lights": {"dir": "plugins/lights", "deps": set(), "doctest": False},
            "qol": {"dir": "tools/cli", "deps": set(), "doctest": False},
        }
        embedded_files.return_value = [
            ("plugins/lights/plugin.toml", False, "libs/plugin-api/src/operations/tests.rs"),
            ("flows/envs/mint.toml", False, "tools/cli/src/commands/flow.rs"),
            ("tools/cli/assets/icon", True, "tools/cli/src/icon.rs"),
        ]
        cases = [
            ("plugins/lights/plugin.toml", "qol-lights qol-plugin-api"),
            ("flows/envs/mint.toml", "qol"),
            ("tools/cli/assets/icon-16.png", "qol"),
            ("flows/envs/other.toml", None),
        ]
        with patch.object(ac, "UBUNTU_EXCLUDE", set()), patch.dict(
            os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}
        ):
            for path, crates in cases:
                with self.subTest(path=path):
                    changed_files.return_value = [path]
                    emit.reset_mock()
                    skip_all.reset_mock()
                    ac.main()
                    if crates is None:
                        skip_all.assert_called_once()
                        emit.assert_not_called()
                    else:
                        self.assertEqual(emit.call_args.args[0]["crates"], crates)

    @patch.object(ac, "embedded_files")
    @patch.object(ac, "emit")
    @patch.object(ac, "skip_all")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_a_file_a_build_script_reads_seeds_that_crate(
        self, changed_files, graph, skip_all, emit, embedded_files
    ):
        graph.return_value = {
            "qol-plugin-ids": {
                "dir": "libs/plugin-ids",
                "deps": set(),
                "doctest": False,
                "build_inputs": ["plugins/*/plugin.toml"],
            },
            "qol-clipboard": {
                "dir": "plugins/clipboard",
                "deps": {"qol-plugin-ids"},
                "doctest": False,
            },
            "qol-lights": {"dir": "plugins/lights", "deps": set(), "doctest": False},
        }
        embedded_files.return_value = []
        cases = [
            ("plugins/lights/plugin.toml", "qol-clipboard qol-lights qol-plugin-ids"),
            ("plugins/lights/src/main.rs", "qol-lights"),
            ("docs/plugin.toml", None),
        ]
        with patch.object(ac, "UBUNTU_EXCLUDE", set()), patch.dict(
            os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}
        ):
            for path, crates in cases:
                with self.subTest(path=path):
                    changed_files.return_value = [path]
                    emit.reset_mock()
                    skip_all.reset_mock()
                    ac.main()
                    if crates is None:
                        skip_all.assert_called_once()
                        emit.assert_not_called()
                    else:
                        self.assertEqual(emit.call_args.args[0]["crates"], crates)

    @patch.object(ac, "embedded_files")
    @patch.object(ac, "emit")
    @patch.object(ac, "skip_all")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_a_file_only_tests_read_runs_that_crate_without_its_dependents(
        self, changed_files, graph, skip_all, emit, embedded_files
    ):
        graph.return_value = {
            "qol-config": {
                "dir": "libs/config",
                "deps": set(),
                "doctest": False,
                "test_inputs": ["plugins/*/qol-config.toml", ".qac/owners.json"],
            },
            "qol-tray": {"dir": "apps/tray", "deps": {"qol-config"}, "doctest": False},
            "qol-shot": {"dir": "plugins/shot", "deps": set(), "doctest": False},
        }
        embedded_files.return_value = []
        cases = [
            (["plugins/shot/qol-config.toml"], "qol-config qol-shot", "qol-config"),
            ([".qac/owners.json"], "qol-config", "qol-config"),
            (["plugins/shot/src/main.rs"], "qol-shot", ""),
            (
                ["plugins/shot/qol-config.toml", "libs/config/src/lib.rs"],
                "qol-config qol-shot qol-tray",
                "",
            ),
            (["docs/qol-config.toml"], None, None),
        ]
        with patch.object(ac, "UBUNTU_EXCLUDE", set()), patch.dict(
            os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}
        ):
            for paths, crates, test_only in cases:
                with self.subTest(paths=paths):
                    changed_files.return_value = paths
                    emit.reset_mock()
                    skip_all.reset_mock()
                    ac.main()
                    if crates is None:
                        skip_all.assert_called_once()
                        emit.assert_not_called()
                        continue
                    plan = emit.call_args.args[0]
                    self.assertEqual(plan["crates"], crates)
                    self.assertEqual(plan["test_only"], test_only)
                    self.assertEqual(
                        plan["ubuntu_test"], " ".join(f"-p {crate}" for crate in crates.split())
                    )

    def test_the_config_guards_run_when_a_plugin_file_changes(self):
        graph = ac.workspace_graph()
        for path in (
            "plugins/shot/plugin.toml",
            "plugins/shot/qol-config.toml",
            "apps/tray/src/settings_surface/platform/core-config.toml",
        ):
            with self.subTest(path=path):
                self.assertTrue((ac.REPO_ROOT / path).is_file())
                self.assertIn("qol-config", ac.input_readers(path, graph, "test_inputs"))

    def test_the_config_guards_run_when_a_file_their_exceptions_name_changes(self):
        graph = ac.workspace_graph()
        owners = json.loads((ac.REPO_ROOT / ".qac/owners.json").read_text())
        exceptions = {
            item["path"]
            for entry in owners.values()
            if entry["owner"] == "libs/config/src/"
            for item in entry["allow"]
        }
        self.assertTrue(exceptions)
        for path in sorted(exceptions):
            with self.subTest(path=path):
                self.assertIn("qol-config", ac.input_readers(path, graph, "test_inputs"))

    @patch.object(ac, "embedded_files")
    @patch.object(ac, "full_workspace")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_embedded_markdown_counts_as_source(
        self, changed_files, graph, full_workspace, embedded_files
    ):
        changed_files.return_value = ["vendor/gpui/README.md"]
        embedded_files.return_value = [("vendor/gpui/README.md", False, "vendor/gpui/src/gpui.rs")]
        with patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            ac.main()
        full_workspace.assert_called_once_with("global file changed: vendor/gpui/README.md")

    @patch.object(ac, "embedded_files")
    @patch.object(ac, "full_workspace")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_unknown_embeds_plan_the_full_workspace(
        self, changed_files, graph, full_workspace, embedded_files
    ):
        changed_files.return_value = ["flows/envs/mint.toml"]
        embedded_files.return_value = None
        with patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            ac.main()
        full_workspace.assert_called_once_with("cannot list the files the sources embed")

    def test_tray_dev_follows_qol_tray_in_the_ubuntu_plan(self):
        pkgs = {
            "qol-tray": {"dir": "apps/tray", "deps": set(), "doctest": False},
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": False},
        }
        cases = [
            ({"qol-tray"}, set(), True),
            ({"qol-tray", "qol-alt-tab"}, set(), True),
            ({"qol-alt-tab"}, set(), False),
            ({"qol-tray"}, {"qol-tray"}, False),
        ]
        for affected, excluded, expected in cases:
            with self.subTest(affected=affected, excluded=excluded):
                with patch.object(ac, "UBUNTU_EXCLUDE", excluded):
                    self.assertIs(ac.affected_outputs(affected, pkgs)["tray_dev"], expected)

    def test_full_workspace_tray_dev_follows_the_ubuntu_excludes(self):
        for excluded, expected in [(set(), True), ({"qol-tray"}, False)]:
            with self.subTest(excluded=excluded):
                with patch.object(ac, "UBUNTU_EXCLUDE", excluded), patch.object(ac, "emit") as emit:
                    ac.full_workspace("test")
                self.assertIs(emit.call_args.args[0]["tray_dev"], expected)

    def test_workspace_gates_and_the_registry_tool_follow_the_affected_crates(self):
        pkgs = {
            "qol-keyremap": {"dir": "plugins/keyremap", "deps": set(), "doctest": False},
            "qol-plugin-registry": {"dir": "tools/plugin-registry", "deps": set(), "doctest": False},
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": False},
        }
        cases = [
            ({"qol-keyremap"}, (True, False, True)),
            ({"qol-plugin-registry"}, (False, False, False)),
            ({"qol-alt-tab"}, (False, False, True)),
        ]
        with patch.object(ac, "UBUNTU_EXCLUDE", {"qol-keyremap"}):
            for affected, expected in cases:
                with self.subTest(affected=affected):
                    outputs = ac.affected_outputs(affected, pkgs)
                    self.assertEqual(
                        (outputs["ubuntu_skip"], outputs["lint_skip"], outputs["registry_tool_skip"]),
                        expected,
                    )

    @patch.object(ac, "emit")
    @patch.object(ac, "lock_changed_packages")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_member_only_lock_change_seeds_those_members(
        self, changed_files, graph, lock_changed_packages, emit
    ):
        changed_files.return_value = ["Cargo.lock"]
        graph.return_value = {
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": True},
            "unrelated": {"dir": "libs/unrelated", "deps": set(), "doctest": True},
        }
        lock_changed_packages.return_value = {"qol-alt-tab"}
        with patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            ac.main()

        self.assertIn("-p qol-alt-tab", emit.call_args.args[0]["ubuntu_build"])
        self.assertNotIn("unrelated", emit.call_args.args[0]["ubuntu_build"])
        self.assertIs(emit.call_args.args[0]["full"], False)

    @patch.object(ac, "full_workspace")
    @patch.object(ac, "lock_changed_packages")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_third_party_lock_change_uses_full_workspace(
        self, changed_files, graph, lock_changed_packages, full_workspace
    ):
        changed_files.return_value = ["Cargo.lock"]
        graph.return_value = {
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": True},
            "unrelated": {"dir": "libs/unrelated", "deps": set(), "doctest": True},
        }
        lock_changed_packages.return_value = {"serde"}
        with patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            ac.main()

        full_workspace.assert_called_once()
        self.assertIn("serde", full_workspace.call_args.args[0])

    @patch.object(ac, "full_workspace")
    @patch.object(ac, "lock_changed_packages")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_unreadable_lock_uses_full_workspace(
        self, changed_files, graph, lock_changed_packages, full_workspace
    ):
        changed_files.return_value = ["Cargo.lock"]
        graph.return_value = {
            "qol-alt-tab": {"dir": "plugins/alt-tab", "deps": set(), "doctest": True},
        }
        lock_changed_packages.return_value = None
        with patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            ac.main()

        full_workspace.assert_called_once_with("Cargo.lock diff unreadable")

    @patch.object(ac, "run")
    def test_lock_change_set_is_keyed_by_name_and_version(self, run):
        before = (
            '[[package]]\nname = "qol-alt-tab"\nversion = "0.1.0"\n'
            'dependencies = ["qol-runtime"]\n\n'
            '[[package]]\nname = "serde"\nversion = "1.0.0"\n\n'
            '[[package]]\nname = "unrelated"\nversion = "0.2.0"\n'
        )
        after = (
            '[[package]]\nname = "qol-alt-tab"\nversion = "0.1.0"\n'
            'dependencies = ["qol-runtime", "tracing"]\n\n'
            '[[package]]\nname = "serde"\nversion = "1.0.0"\n\n'
            '[[package]]\nname = "unrelated"\nversion = "0.2.0"\n'
        )
        run.side_effect = [
            subprocess.CompletedProcess([], 0, before, ""),
            subprocess.CompletedProcess([], 0, after, ""),
        ]

        self.assertEqual(ac.lock_changed_packages("base", "head"), {"qol-alt-tab"})

    @patch.object(ac, "run")
    def test_removed_path_package_is_not_a_lock_change(self, run):
        before = (
            '[[package]]\nname = "qol-ide-checkout"\nversion = "0.3.0"\n\n'
            '[[package]]\nname = "serde"\nversion = "1.0.0"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        )
        after = (
            '[[package]]\nname = "serde"\nversion = "1.0.0"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        )
        run.side_effect = [
            subprocess.CompletedProcess([], 0, before, ""),
            subprocess.CompletedProcess([], 0, after, ""),
        ]

        self.assertEqual(ac.lock_changed_packages("base", "head"), set())

    @patch.object(ac, "run")
    def test_workspace_metadata_is_locked(self, run):
        run.return_value.returncode = 1

        self.assertIsNone(ac.workspace_graph())

        self.assertEqual(
            run.call_args.args[0],
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        )

    @patch.object(ac, "emit")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_windows_targets_track_affected_packages(self, changed_files, graph, emit):
        graph.return_value = {
            "foundation": {"dir": "libs/foundation", "deps": set(), "doctest": True},
            "qol-process": {"dir": "libs/process", "deps": {"foundation"}, "doctest": True},
            "qol-dev-build": {
                "dir": "libs/dev-build",
                "deps": {"qol-process"},
                "doctest": True,
            },
            "qol": {"dir": "tools/cli", "deps": {"qol-dev-build"}, "doctest": False},
            "qol-launcher": {
                "dir": "plugins/launcher",
                "deps": {"qol-process"},
                "doctest": False,
            },
            "unrelated": {"dir": "libs/unrelated", "deps": set(), "doctest": True},
        }
        cases = [
            ("libs/process/src/lib.rs", "qol-process"),
            ("libs/process/src/lib.rs", "qol-dev-build"),
            ("libs/foundation/src/lib.rs", "qol-process"),
            ("libs/dev-build/src/lib.rs", "qol-dev-build"),
            ("tools/cli/src/main.rs", "qol"),
            ("plugins/launcher/src/lib.rs", "qol-launcher"),
            ("libs/unrelated/src/lib.rs", "unrelated"),
        ]
        with patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            for path, checked in cases:
                with self.subTest(path=path, checked=checked):
                    changed_files.return_value = [path]
                    emit.reset_mock()

                    ac.main()

                    self.assertIn(
                        f"-p {checked}", emit.call_args.args[0]["windows_clippy"]
                    )
                    self.assertIn("--all-targets", emit.call_args.args[0]["windows_clippy"])
                    self.assertIn(f"-p {checked}", emit.call_args.args[0]["windows_test"])
                    self.assertIs(emit.call_args.args[0]["windows_skip"], False)
                    self.assertIs(
                        emit.call_args.args[0]["ubuntu_doctest"],
                        path not in ("tools/cli/src/main.rs", "plugins/launcher/src/lib.rs"),
                    )

    @patch.object(ac, "emit")
    @patch.object(ac, "workspace_graph")
    @patch.object(ac, "changed_files")
    def test_windows_plan_drops_plugins_that_do_not_list_windows(
        self, changed_files, graph, emit
    ):
        graph.return_value = {
            "shared": {"dir": "libs/shared", "deps": set(), "doctest": True},
            "qol-everywhere": {"dir": "plugins/everywhere", "deps": {"shared"}, "doctest": False},
            "qol-unix-only": {"dir": "plugins/unix-only", "deps": {"shared"}, "doctest": False},
        }
        changed_files.return_value = ["libs/shared/src/lib.rs"]
        cases = [
            ("windows_clippy", "-p qol-everywhere", True),
            ("windows_clippy", "-p qol-unix-only", False),
            ("windows_test", "-p shared", True),
            ("windows_test", "-p qol-unix-only", False),
            ("ubuntu_test", "-p qol-unix-only", True),
        ]
        with patch.object(ac, "WINDOWS_EXCLUDE", {"qol-unix-only"}), patch.object(
            ac, "UBUNTU_EXCLUDE", set()
        ), patch.dict(os.environ, {"BASE_SHA": "base", "HEAD_SHA": "head"}):
            ac.main()
        for key, flag, expected in cases:
            with self.subTest(key=key, flag=flag):
                self.assertEqual(flag in emit.call_args.args[0][key], expected)

    def test_documentation_targets_follow_cargo_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers=["binary", "library", "disabled"]\nresolver="2"\n'
            )
            for name in ["binary", "library", "disabled"]:
                package = root / name
                (package / "src").mkdir(parents=True)
                manifest = f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n'
                if name == "disabled":
                    manifest += '[lib]\ndoctest=false\n'
                (package / "Cargo.toml").write_text(manifest)
                source = "main.rs" if name == "binary" else "lib.rs"
                (package / "src" / source).write_text("fn main() {}" if name == "binary" else "")
            subprocess.run(
                ["cargo", "generate-lockfile", "--offline"], cwd=root, check=True,
                capture_output=True,
            )
            with patch.object(ac, "run", side_effect=lambda argv: subprocess.run(
                argv, cwd=root, capture_output=True, text=True,
            )):
                graph = ac.workspace_graph()
            self.assertEqual(
                {name: package["doctest"] for name, package in graph.items()},
                {"binary": False, "library": True, "disabled": False},
            )

    def test_declared_inputs_resolve_from_the_crate_folder(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers=["libs/ids", "plain"]\nresolver="2"\n'
            )
            manifests = {
                "libs/ids": '[package.metadata.qol]\nbuild-inputs=["../../plugins/*/plugin.toml"]\n'
                'test-inputs=["../../plugins/*/qol-config.toml"]\n',
                "plain": "",
            }
            for folder, metadata in manifests.items():
                package = root / folder
                (package / "src").mkdir(parents=True)
                name = Path(folder).name
                (package / "Cargo.toml").write_text(
                    f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n{metadata}'
                )
                (package / "src" / "lib.rs").write_text("")
            subprocess.run(
                ["cargo", "generate-lockfile", "--offline"], cwd=root, check=True,
                capture_output=True,
            )
            with patch.object(ac, "run", side_effect=lambda argv: subprocess.run(
                argv, cwd=root, capture_output=True, text=True,
            )):
                graph = ac.workspace_graph()
            self.assertEqual(
                {name: package["build_inputs"] for name, package in graph.items()},
                {"ids": ["plugins/*/plugin.toml"], "plain": []},
            )
            self.assertEqual(
                {name: package["test_inputs"] for name, package in graph.items()},
                {"ids": ["plugins/*/qol-config.toml"], "plain": []},
            )


if __name__ == "__main__":
    unittest.main()
