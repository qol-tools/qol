import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import live_test  # noqa: E402
import live_test_build as build  # noqa: E402

LISTED = live_test.patterns(live_test.PATHS_FILE.read_text(encoding="utf-8"))


def graph(**deps: list[str]) -> dict:
    dirs = {
        "qol-gpui": "libs/gpui",
        "qol-sessions-engine": "libs/sessions-engine",
        "qol-tray": "apps/tray",
        "qol-cli-sessions": "plugins/cli-sessions",
        "qol-shot": "plugins/shot",
        "qol-bluetooth": "plugins/bluetooth",
        "qol": "tools/cli",
    }
    return {
        name: {"dir": directory, "deps": set(deps.get(name, [])), "doctest": False}
        for name, directory in dirs.items()
    }


GRAPH = graph(
    **{
        "qol-tray": ["qol-gpui"],
        "qol-cli-sessions": ["qol-sessions-engine", "qol-gpui"],
        "qol-shot": ["qol-gpui"],
        "qol": ["qol-sessions-engine"],
    }
)
UNITS = {
    "qol-cli-sessions": {"id": "qol-cli-sessions", "version": "0.127.1", "platforms": ["linux", "macos"]},
    "qol-shot": {"id": "qol-shot", "version": "1.4.0", "platforms": ["linux"]},
    "qol-bluetooth": {"id": "qol-bluetooth", "version": "2.0.0", "platforms": ["macos"]},
}


class PlanTests(unittest.TestCase):
    def test_a_change_off_the_list_builds_nothing(self):
        result = build.plan(["libs/sessions-engine/src/switchboard/mod.rs"], LISTED, GRAPH, UNITS, "3.0.0")
        self.assertEqual(result, {"found": [], "orphans": [], "plugins": [], "units": [], "tray": ""})

    def test_the_agent_rows_build_the_plugin_that_draws_them(self):
        result = build.plan(
            ["libs/sessions-engine/src/switchboard/rows.rs", "libs/sessions-engine/src/switchboard/mod.rs"],
            LISTED,
            GRAPH,
            UNITS,
            "3.0.0",
        )
        self.assertEqual(result["plugins"], ["qol-cli-sessions-v0.127.1"])
        self.assertEqual(result["tray"], "")

    def test_a_needed_test_builds_every_crate_the_pull_request_changes(self):
        result = build.plan(
            ["plugins/shot/src/ui/panel.rs", "apps/tray/src/hotkeys/capture/platform/macos/relay.rs", "README.md"],
            LISTED,
            GRAPH,
            UNITS,
            "3.0.0",
        )
        self.assertEqual(result["plugins"], ["qol-shot-v1.4.0"])
        self.assertEqual(result["tray"], "qol-tray-v3.0.0")
        self.assertEqual(result["orphans"], [])

    def test_a_shared_ui_lib_builds_its_linux_plugins_and_the_tray(self):
        result = build.plan(["libs/gpui/src/kit.rs"], LISTED, GRAPH, UNITS, "3.0.0")
        self.assertEqual(result["plugins"], ["qol-cli-sessions-v0.127.1", "qol-shot-v1.4.0"])
        self.assertEqual(result["tray"], "qol-tray-v3.0.0")

    def test_a_plugin_without_linux_is_left_out_and_the_job_says_so(self):
        result = build.plan(["plugins/bluetooth/src/ui/panel.rs"], LISTED, GRAPH, UNITS, "3.0.0")
        self.assertEqual(result["plugins"], [])
        self.assertEqual(len(result["found"]), 1)
        code, message = build.verdict(result)
        self.assertEqual(code, 0)
        self.assertTrue(message.startswith("::warning::"), message)

    def test_each_platform_builds_only_the_plugins_that_run_on_it(self):
        changed = ["libs/gpui/src/kit.rs", "plugins/bluetooth/src/ui/panel.rs"]
        cases = {
            "linux": ["qol-cli-sessions-v0.127.1", "qol-shot-v1.4.0"],
            "macos": ["qol-bluetooth-v2.0.0", "qol-cli-sessions-v0.127.1"],
        }
        for platform, plugins in cases.items():
            with self.subTest(platform=platform):
                result = build.plan(changed, LISTED, GRAPH, UNITS, "3.0.0", platform=platform)
                self.assertEqual(result["plugins"], plugins)
                self.assertEqual(result["tray"], "qol-tray-v3.0.0")

    def test_a_plugin_only_on_linux_leaves_the_macos_build_empty_and_says_so(self):
        result = build.plan(["plugins/shot/src/ui/panel.rs"], LISTED, GRAPH, UNITS, "3.0.0", platform="macos")
        self.assertEqual(result["plugins"], [])
        code, message = build.verdict(result, "macos")
        self.assertEqual(code, 0)
        self.assertIn("runs on macOS", message)

    def test_a_patched_vendor_crate_builds_every_crate_that_uses_it(self):
        patches = {"vendor/gpui": "gpui"}
        users = {"gpui": {"qol-gpui", "qol-shot"}}
        result = build.plan(["vendor/gpui/src/text.rs"], LISTED, GRAPH, UNITS, "3.0.0", patches, users)
        self.assertEqual(result["orphans"], [])
        self.assertEqual(result["plugins"], ["qol-cli-sessions-v0.127.1", "qol-shot-v1.4.0"])
        self.assertEqual(result["tray"], "qol-tray-v3.0.0")

    def test_a_listed_file_no_crate_builds_fails_the_job(self):
        result = build.plan(["vendor/gpui/src/text.rs"], LISTED, GRAPH, UNITS, "3.0.0")
        self.assertEqual(result["orphans"], ["vendor/gpui/src/text.rs"])
        code, message = build.verdict(result)
        self.assertEqual(code, 1)
        self.assertIn("vendor/gpui/src/text.rs", message)

    def test_the_repository_patches_name_the_vendored_gpui(self):
        self.assertEqual(build.patched_paths(build.ROOT).get("vendor/gpui"), "gpui")
        declared = build.declared_dependencies(
            {"dependencies": {"a": "1"}, "target": {"cfg(unix)": {"dependencies": {"b": "1"}}}}
        )
        self.assertEqual(declared, {"a", "b"})

    def test_outputs_say_whether_anything_builds(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "out"
            build.emit(str(out), {"plugins": ["a-v1.0.0", "b-v1.0.0"], "tray": ""})
            build.emit(str(out), {"plugins": [], "tray": ""})
            self.assertEqual(
                out.read_text().splitlines(),
                [
                    "plugin_tags=a-v1.0.0 b-v1.0.0",
                    "tray_tag=",
                    "build=true",
                    "plugin_tags=",
                    "tray_tag=",
                    "build=false",
                ],
            )

    def test_the_manifest_names_the_pull_request_and_its_commit(self):
        files = [{"id": "a", "version": "1.0.0", "tag": "a-v1.0.0", "file": "a-linux-x86_64", "bin_name": "a"}]
        body = build.manifest({"plugins": ["a-v1.0.0"], "tray": "qol-tray-v3.0.0"}, "412", "abc", "77", files)
        self.assertEqual(body["pull_request"], 412)
        self.assertEqual(body["plugins"], files)
        self.assertEqual(body["run_id"], 77)
        self.assertEqual(body["head_sha"], "abc")
        self.assertEqual(json.loads(json.dumps(body))["tray"], "qol-tray-v3.0.0")

    def test_the_manifest_names_the_file_and_the_installed_binary(self):
        units = build.plugin_units(build.ROOT)
        entry = build.installed_files(build.ROOT, units["qol-cli-sessions"])
        self.assertEqual(entry["bin_name"], "qol-cli-sessions")
        self.assertEqual(entry["tag"], f"qol-cli-sessions-v{units['qol-cli-sessions']['version']}")
        self.assertTrue(entry["file"].startswith("qol-cli-sessions"), entry)

    def test_the_manifest_names_the_settings_files_a_plugin_ships(self):
        units = build.plugin_units(build.ROOT)
        entry = build.installed_files(build.ROOT, units["qol-cli-sessions"])
        self.assertEqual(entry["contract_files"], ["qol-config.toml", "qol-runtime.toml"])

    def test_the_build_carries_each_settings_file_and_the_plugin_toml_beside_the_binary(self):
        cases = [
            ("settings and plugin.toml", True, ["plugin.toml", "qol-config.toml"]),
            ("settings only", False, ["qol-config.toml"]),
        ]
        for case, plugin_toml, expected in cases:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                plugin = root / "plugins/demo"
                plugin.mkdir(parents=True)
                (plugin / "qol-config.toml").write_text("page", encoding="utf-8")
                (plugin / "plugin.toml").write_text("[plugin]", encoding="utf-8")
                unit = {"dir": "plugins/demo"}
                entry = {
                    "tag": "qol-demo-v1.0.0",
                    "contract_files": build.contract_files(root, unit),
                    "plugin_toml": plugin_toml,
                }
                self.assertEqual(entry["contract_files"], ["qol-config.toml"])
                build.stage_plugin_files(root, unit, entry, root / "out")
                staged = root / "out/plugins/qol-demo-v1.0.0"
                self.assertEqual(sorted(path.name for path in staged.iterdir()), expected)
                self.assertEqual((staged / "qol-config.toml").read_text(encoding="utf-8"), "page")

    def test_every_repository_plugin_carries_its_plugin_toml(self):
        units = build.plugin_units(build.ROOT)
        for name, unit in units.items():
            platforms = [platform for platform in unit["platforms"] if platform in build.PLATFORMS]
            for platform in platforms:
                with self.subTest(package=name, platform=platform):
                    self.assertIs(build.installed_files(build.ROOT, unit, platform)["plugin_toml"], True)

    def test_a_reader_before_plugin_toml_still_accepts_the_manifest(self):
        units = build.plugin_units(build.ROOT)
        entry = build.installed_files(build.ROOT, units["qol-cli-sessions"])
        body = json.loads(json.dumps(build.manifest({"plugins": [entry["tag"]], "tray": ""}, "412", "abc", "77", [entry])))
        self.assertEqual(body["schema"], 1)
        old_fields = {"pull_request": int, "head_sha": str, "target": str, "plugins": list, "tray": str}
        for field, kind in old_fields.items():
            self.assertIsInstance(body[field], kind, field)
        plugin = body["plugins"][0]
        for field in ("id", "version", "tag", "file", "bin_name"):
            self.assertIsInstance(plugin[field], str, field)
        self.assertTrue(set(plugin["contract_files"]) <= set(build.CONTRACT_FILES), plugin)
        self.assertNotIn(build.PLUGIN_TOML, plugin["contract_files"])
        self.assertIs(plugin["plugin_toml"], True)

    def test_each_platform_names_its_own_release_file_and_target(self):
        units = build.plugin_units(build.ROOT)
        files = {
            platform: build.installed_files(build.ROOT, units["qol-cli-sessions"], platform)["file"]
            for platform in build.PLATFORMS
        }
        self.assertEqual(files["linux"], "qol-cli-sessions-linux-x86_64")
        self.assertEqual(files["macos"], "qol-cli-sessions-macos-aarch64")
        body = build.manifest({"plugins": [], "tray": ""}, "412", "abc", "77", [], "macos")
        self.assertEqual(body["target"], "aarch64-apple-darwin")
        self.assertEqual(build.manifest({"plugins": [], "tray": ""}, "412", "abc", "77", [])["target"], "x86_64-unknown-linux-gnu")

    def test_every_repository_plugin_maps_to_an_id_and_its_version(self):
        units = build.plugin_units(build.ROOT)
        self.assertEqual(units["qol-cli-sessions"]["id"], "qol-cli-sessions")
        for name, unit in units.items():
            with self.subTest(package=name):
                self.assertRegex(f"{unit['id']}-v{unit['version']}", r"^[a-z0-9][a-z0-9-]*-v[0-9]+\.[0-9]+\.[0-9]+$")


class NeededTests(unittest.TestCase):
    def needed(self, files: list[str]) -> str:
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "output"
            args = build.parser().parse_args(["needed", "--github-output", str(output)])
            with mock.patch.dict("os.environ", {"REPO": "o/r", "PR_NUMBER": "7"}):
                with mock.patch.object(build.live_test, "changed_files", return_value=files):
                    with mock.patch("sys.stdout"):
                        self.assertEqual(args.handler(args), 0)
            return output.read_text()

    def test_a_change_needs_the_build_only_when_a_listed_file_changed(self):
        self.assertEqual(self.needed(["docs/a.md"]), "needed=false\n")
        self.assertEqual(self.needed(["docs/a.md", "plugins/shot/src/ui/panel.rs"]), "needed=true\n")


if __name__ == "__main__":
    unittest.main()
