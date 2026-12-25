import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

_SPEC = importlib.util.spec_from_file_location(
    "plugin_version", Path(__file__).resolve().parents[1] / "plugin_version.py"
)
pv = importlib.util.module_from_spec(_SPEC)
sys.modules["plugin_version"] = pv
_SPEC.loader.exec_module(pv)


def write_plugin(plugins_dir: Path, dir_name: str, plugin_id: str, version: str, package: str):
    crate = plugins_dir / dir_name
    crate.mkdir(parents=True)
    (crate / "plugin.toml").write_text(
        f'[plugin]\nid = "{plugin_id}"\nname = "X"\ndescription = "x"\n'
        f'version = "{version}"\nplatforms = ["linux"]\n'
    )
    (crate / "Cargo.toml").write_text(
        f'[package]\nname = "{package}"\nversion = "{version}"\n'
    )
    return crate


def package_map(*names: str) -> dict:
    return {
        name: pv.Package(
            name=name,
            directory=Path("/x"),
            rel_dir="x",
            manifest=Path("/x/Cargo.toml"),
            deps=set(),
            external_deps=set(),
        )
        for name in names
    }


def git(root: Path, *args: str, env: dict[str, str] | None = None) -> str:
    result = subprocess.run(
        ["git", "-C", str(root), *args],
        capture_output=True,
        text=True,
        check=True,
        env=env,
    )
    return result.stdout.strip()


class DiscoverPluginsTests(unittest.TestCase):
    def setUp(self):
        import tempfile

        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "plugins").mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_discovers_plugins_by_manifest_identity(self):
        write_plugin(self.root / "plugins", "qol-shot", "qol-shot", "1.7.1", "qol-shot")
        write_plugin(self.root / "plugins", "alt-tab", "qol-alt-tab", "0.1.0", "qol-alt-tab")
        plugins = pv.discover_plugins(self.root, package_map("qol-shot", "qol-alt-tab"), None)
        ids = sorted(p.id for p in plugins)
        self.assertEqual(ids, ["qol-alt-tab", "qol-shot"])

    def test_ignores_dirs_without_plugin_toml(self):
        write_plugin(self.root / "plugins", "qol-shot", "qol-shot", "1.7.1", "qol-shot")
        (self.root / "plugins" / "not-a-plugin").mkdir()
        (self.root / "plugins" / "not-a-plugin" / "README.md").write_text("hi")
        plugins = pv.discover_plugins(self.root, package_map("qol-shot"), None)
        self.assertEqual([p.id for p in plugins], ["qol-shot"])

    def test_excludes_template(self):
        write_plugin(self.root / "plugins", "template", "qol-template", "0.1.0", "tmpl")
        write_plugin(self.root / "plugins", "qol-shot", "qol-shot", "1.7.1", "qol-shot")
        plugins = pv.discover_plugins(self.root, package_map("tmpl", "qol-shot"), None)
        self.assertEqual([p.id for p in plugins], ["qol-shot"])

    def test_directory_name_is_independent_from_plugin_id(self):
        write_plugin(self.root / "plugins", "shot", "qol-shot", "1.7.1", "qol-shot")
        plugins = pv.discover_plugins(self.root, package_map("qol-shot"), None)
        self.assertEqual(plugins[0].id, "qol-shot")
        self.assertEqual(plugins[0].directory.name, "shot")

    def test_rejects_duplicate_declared_ids(self):
        write_plugin(self.root / "plugins", "first", "qol-shot", "1.7.1", "first")
        write_plugin(self.root / "plugins", "second", "qol-shot", "1.7.1", "second")
        with self.assertRaises(RuntimeError):
            pv.discover_plugins(self.root, package_map("first", "second"), None)


class ManifestParityTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "plugins").mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def _units(self):
        return pv.discover_plugins(self.root, package_map("qol-shot", "qol-keyremap"), None)

    def test_matching_manifests_pass(self):
        write_plugin(self.root / "plugins", "keyremap", "qol-keyremap", "1.29.0", "qol-keyremap")
        pv.assert_manifest_parity(self._units())

    def test_plugin_toml_bumped_alone_is_rejected(self):
        crate = write_plugin(
            self.root / "plugins", "keyremap", "qol-keyremap", "1.29.0", "qol-keyremap"
        )
        (crate / "plugin.toml").write_text(
            (crate / "plugin.toml").read_text().replace('version = "1.29.0"', 'version = "1.30.0"')
        )
        with self.assertRaises(RuntimeError) as caught:
            pv.assert_manifest_parity(self._units())
        self.assertIn("qol-keyremap", str(caught.exception))
        self.assertIn("cargo=1.29.0", str(caught.exception))
        self.assertIn("plugin=1.30.0", str(caught.exception))

    def test_cargo_toml_bumped_alone_is_rejected(self):
        crate = write_plugin(
            self.root / "plugins", "keyremap", "qol-keyremap", "1.29.0", "qol-keyremap"
        )
        (crate / "Cargo.toml").write_text(
            (crate / "Cargo.toml").read_text().replace('version = "1.29.0"', 'version = "1.30.0"')
        )
        with self.assertRaises(RuntimeError):
            pv.assert_manifest_parity(self._units())


class InitialReleasePlanTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, "init", "--quiet")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "fixture@example.invalid")

    def tearDown(self):
        self.tmp.cleanup()

    def _plugin(self, plugin_id: str, version: str) -> "pv.ReleaseUnit":
        return pv.ReleaseUnit(
            id=plugin_id,
            directory=Path("/x") / plugin_id,
            package_name=plugin_id,
            cargo_manifest=Path("/x/Cargo.toml"),
            cargo_version=version,
            plugin_manifest=Path("/x/plugin.toml"),
            plugin_version=version,
        )

    def test_bootstraps_manifest_version_with_id_prefixed_tag(self):
        plan = pv.initial_release_plan(self.root, self._plugin("qol-shot", "1.7.1"))
        self.assertEqual(plan.new_version, "1.7.1")
        self.assertEqual(plan.old_version, "1.7.1")
        self.assertEqual(plan.tag, "qol-shot-v1.7.1", "tag prefix is the manifest id, no plugin- assumption")
        self.assertEqual(plan.bump, "initial")

    def test_host_unit_tag_uses_id_prefix_without_plugin_manifest(self):
        host = pv.ReleaseUnit(
            id="qol-tray",
            directory=Path("/x/apps/tray"),
            package_name="qol-tray",
            cargo_manifest=Path("/x/apps/tray/Cargo.toml"),
            cargo_version="3.16.0",
        )
        self.assertIsNone(host.plugin_manifest, "host app has no plugin.toml")
        plan = pv.initial_release_plan(self.root, host)
        self.assertEqual(plan.tag, "qol-tray-v3.16.0")


class LegacyTagInitialPlanTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, "init", "--quiet")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "fixture@example.invalid")
        (self.root / "README.md").write_text("baseline\n")
        git(self.root, "add", ".")
        git(self.root, "commit", "--quiet", "-m", "baseline")

    def tearDown(self):
        self.tmp.cleanup()

    def _unit(self, plugin_id: str, version: str) -> "pv.ReleaseUnit":
        return pv.ReleaseUnit(
            id=plugin_id,
            directory=Path("/x") / plugin_id,
            package_name=plugin_id,
            cargo_manifest=Path("/x/Cargo.toml"),
            cargo_version=version,
            plugin_manifest=Path("/x/plugin.toml"),
            plugin_version=version,
        )

    def test_legacy_tag_below_planned_version_is_accepted(self):
        git(self.root, "tag", "plugin-lights-v1.44.0")
        plan = pv.initial_release_plan(self.root, self._unit("qol-lights", "1.45.0"))
        self.assertEqual(plan.old_version, "1.45.0")
        self.assertEqual(plan.new_version, "1.45.0")
        self.assertEqual(plan.tag, "qol-lights-v1.45.0")
        self.assertEqual(plan.bump, "initial")

    def test_legacy_tag_equal_to_planned_version_is_rejected(self):
        git(self.root, "tag", "plugin-lights-v1.45.0")
        with self.assertRaisesRegex(RuntimeError, "plugin-lights-v1.45.0"):
            pv.initial_release_plan(self.root, self._unit("qol-lights", "1.45.0"))

    def test_legacy_tag_above_planned_version_is_rejected(self):
        git(self.root, "tag", "plugin-lights-v1.46.0")
        with self.assertRaisesRegex(RuntimeError, "must be greater"):
            pv.initial_release_plan(self.root, self._unit("qol-lights", "1.45.0"))

    def test_without_legacy_tags_initial_plan_is_unchanged(self):
        plan = pv.initial_release_plan(self.root, self._unit("qol-lights", "1.45.0"))
        self.assertEqual(plan.new_version, "1.45.0")
        self.assertEqual(plan.tag, "qol-lights-v1.45.0")
        self.assertEqual(plan.bump, "initial")


def write_host(root: Path, rel_dir: str, package: str, version: str) -> Path:
    crate = root / rel_dir
    crate.mkdir(parents=True)
    (crate / "Cargo.toml").write_text(
        f'[package]\nname = "{package}"\nversion = "{version}"\n'
    )
    return crate


class DiscoverHostUnitsTests(unittest.TestCase):
    def setUp(self):
        import tempfile

        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_discovers_host_app_without_plugin_toml(self):
        write_host(self.root, "apps/tray", "qol-tray", "3.16.0")
        units = pv.discover_host_units(self.root, package_map("qol-tray"), None)
        self.assertEqual([u.id for u in units], ["qol-tray"])
        self.assertIsNone(units[0].plugin_manifest)
        self.assertEqual(units[0].cargo_version, "3.16.0")

    def test_selection_picks_host_unit(self):
        write_host(self.root, "apps/tray", "qol-tray", "3.16.0")
        units = pv.discover_host_units(self.root, package_map("qol-tray"), "qol-tray")
        self.assertEqual([u.id for u in units], ["qol-tray"])

    def test_selection_excludes_unmatched_host(self):
        write_host(self.root, "apps/tray", "qol-tray", "3.16.0")
        self.assertEqual(pv.discover_host_units(self.root, package_map("qol-tray"), "qol-shot"), [])

    def test_unknown_selection_raises_across_all_units(self):
        (self.root / "plugins").mkdir()
        write_host(self.root, "apps/tray", "qol-tray", "3.16.0")
        with self.assertRaises(RuntimeError):
            pv.discover_release_units(self.root, package_map("qol-tray"), "does-not-exist")


class ApplyHostPlanTests(unittest.TestCase):
    def setUp(self):
        import tempfile

        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_bumps_cargo_and_lock_without_touching_plugin_manifest(self):
        crate = write_host(self.root, "apps/tray", "qol-tray", "3.16.0")
        (self.root / "Cargo.lock").write_text(
            '[[package]]\nname = "qol-tray"\nversion = "3.16.0"\n'
        )
        unit = pv.ReleaseUnit(
            id="qol-tray",
            directory=crate,
            package_name="qol-tray",
            cargo_manifest=crate / "Cargo.toml",
            cargo_version="3.16.0",
        )
        plan = pv.ReleasePlan(
            unit=unit,
            old_version="3.16.0",
            new_version="3.17.0",
            tag="qol-tray-v3.17.0",
            bump="minor",
            commit_count=4,
        )
        changed = pv.apply_plans(self.root, [plan])
        self.assertTrue(changed)
        self.assertEqual(pv.package_version(crate / "Cargo.toml"), "3.17.0")
        self.assertIn('version = "3.17.0"', (self.root / "Cargo.lock").read_text())
        self.assertFalse((crate / "plugin.toml").exists(), "host release must not create a plugin.toml")


class LoadPackagesTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_workspace_hack_dependency_is_skipped(self):
        (self.root / "Cargo.toml").write_text('[workspace]\nmembers = ["libs/*", "plugins/*"]\n')
        (self.root / "libs/workspace-hack").mkdir(parents=True)
        (self.root / "libs/workspace-hack/Cargo.toml").write_text(
            '[package]\nname = "workspace-hack"\nversion = "0.1.0"\n'
        )
        (self.root / "plugins/fixture").mkdir(parents=True)
        (self.root / "plugins/fixture/Cargo.toml").write_text(
            '[package]\nname = "fixture-package"\nversion = "1.2.3"\n\n'
            '[dependencies]\nworkspace-hack.workspace = true\n'
        )
        packages = pv.load_packages(self.root)
        self.assertIn("workspace-hack", packages)
        self.assertNotIn(pv.WORKSPACE_HACK_PACKAGE, packages["fixture-package"].deps)


class VersionBumpCommitTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, "init", "--quiet")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "fixture@example.invalid")
        write_host(self.root, "apps/tray", "qol-tray", "3.40.5")
        write_plugin(
            self.root / "plugins",
            "fixture",
            "plugin-fixture",
            "1.2.3",
            "fixture-package",
        )
        (self.root / "Cargo.lock").write_text(
            'version = 4\n\n'
            '[[package]]\nname = "fixture-package"\nversion = "1.2.3"\n\n'
            '[[package]]\nname = "qol-tray"\nversion = "3.40.5"\n'
        )
        git(self.root, "add", ".")
        git(self.root, "commit", "--quiet", "-m", "feat: baseline")
        self.parent = git(self.root, "rev-parse", "HEAD")

    def tearDown(self):
        self.tmp.cleanup()

    def replace(self, path: str, old: str, new: str) -> None:
        target = self.root / path
        target.write_text(target.read_text().replace(old, new))

    def commit(self, bot: bool = True) -> str:
        git(self.root, "add", ".")
        if not bot:
            git(self.root, "commit", "--quiet", "-m", pv.VERSION_BUMP_SUBJECT)
            return git(self.root, "rev-parse", "HEAD")
        env = dict(os.environ)
        env.update(
            {
                "GIT_AUTHOR_NAME": pv.VERSION_BUMP_BOT_NAME,
                "GIT_AUTHOR_EMAIL": pv.VERSION_BUMP_BOT_EMAIL,
                "GIT_COMMITTER_NAME": pv.VERSION_BUMP_BOT_NAME,
                "GIT_COMMITTER_EMAIL": pv.VERSION_BUMP_BOT_EMAIL,
            }
        )
        git(
            self.root,
            "commit",
            "--quiet",
            "-m",
            pv.VERSION_BUMP_SUBJECT,
            env=env,
        )
        return git(self.root, "rev-parse", "HEAD")

    def test_accepts_matching_release_unit_and_lock_versions(self):
        changes = [
            ("apps/tray/Cargo.toml", "3.40.5", "3.40.6"),
            ("plugins/fixture/Cargo.toml", "1.2.3", "1.3.0"),
            ("plugins/fixture/plugin.toml", "1.2.3", "1.3.0"),
            ("Cargo.lock", "3.40.5", "3.40.6"),
            ("Cargo.lock", "1.2.3", "1.3.0"),
        ]
        for path, old, new in changes:
            self.replace(path, old, new)
        sha = self.commit()

        self.assertEqual(
            pv.verified_version_bump_parent(self.root, sha),
            self.parent,
        )

    def test_rejects_manifest_changes_beyond_versions(self):
        self.replace("apps/tray/Cargo.toml", "3.40.5", "3.40.6")
        self.replace("Cargo.lock", "3.40.5", "3.40.6")
        with (self.root / "apps/tray/Cargo.toml").open("a") as handle:
            handle.write('description = "changed"\n')
        sha = self.commit()

        with self.assertRaisesRegex(RuntimeError, "changed more than"):
            pv.verified_version_bump_parent(self.root, sha)

    def test_rejects_mismatched_plugin_versions(self):
        self.replace("plugins/fixture/Cargo.toml", "1.2.3", "1.2.4")
        self.replace("plugins/fixture/plugin.toml", "1.2.3", "1.3.0")
        self.replace("Cargo.lock", "1.2.3", "1.2.4")
        sha = self.commit()

        with self.assertRaisesRegex(RuntimeError, "versions differ"):
            pv.verified_version_bump_parent(self.root, sha)

    def test_rejects_non_bot_commits(self):
        self.replace("apps/tray/Cargo.toml", "3.40.5", "3.40.6")
        self.replace("Cargo.lock", "3.40.5", "3.40.6")
        sha = self.commit(bot=False)

        with self.assertRaisesRegex(RuntimeError, "not an exact"):
            pv.verified_version_bump_parent(self.root, sha)


class RootManifestImpactTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, "init", "--quiet")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "fixture@example.invalid")
        self.write_root(
            '[workspace]\nresolver = "2"\nmembers = ["plugins/fixture"]\n\n'
            "[profile.dev.package.png]\nopt-level = 2\n"
        )
        git(self.root, "add", ".")
        git(self.root, "commit", "--quiet", "-m", "feat: baseline")

    def tearDown(self):
        self.tmp.cleanup()

    def write_root(self, text: str) -> None:
        (self.root / "Cargo.toml").write_text(text)

    def commit(self) -> str:
        git(self.root, "add", ".")
        git(self.root, "commit", "--quiet", "-m", "chore: root manifest")
        return git(self.root, "rev-parse", "HEAD")

    def test_root_profile_change_affects_all(self):
        self.write_root(
            '[workspace]\nresolver = "2"\nmembers = ["plugins/fixture"]\n\n'
            "[profile.dev.package.png]\nopt-level = 1\n"
        )
        sha = self.commit()

        impact = pv.root_manifest_impact(self.root, sha)

        self.assertTrue(impact.affects_all)
        self.assertEqual(impact.dependencies, frozenset())

    def test_root_profile_entry_removal_affects_all(self):
        self.write_root('[workspace]\nresolver = "2"\nmembers = ["plugins/fixture"]\n')
        sha = self.commit()

        impact = pv.root_manifest_impact(self.root, sha)

        self.assertTrue(impact.affects_all)

    def test_root_workspace_dependency_change_is_classified(self):
        self.write_root(
            '[workspace]\nresolver = "2"\nmembers = ["plugins/fixture"]\n\n'
            '[workspace.dependencies]\nqol-fs = { path = "libs/fs" }\n\n'
            "[profile.dev.package.png]\nopt-level = 2\n"
        )
        sha = self.commit()

        impact = pv.root_manifest_impact(self.root, sha)

        self.assertFalse(impact.affects_all)
        self.assertEqual(impact.dependencies, frozenset({"qol-fs"}))

    def test_unclassified_sections_affect_all_only_when_they_change(self):
        lints = '[workspace.lints.clippy]\nprint_stdout = "deny"\n\n'
        profile = "[profile.dev.package.png]\nopt-level = 2\n"
        workspace = '[workspace]\nresolver = "2"\nmembers = ["plugins/fixture"]\n\n'
        dependency = '[workspace.dependencies]\nqol-fs = { path = "libs/fs" }\n\n'
        cases = [
            ("lints added", workspace + lints + profile, True, frozenset()),
            (
                "dependency added beside unchanged lints",
                workspace + dependency + lints + profile,
                False,
                frozenset({"qol-fs"}),
            ),
            (
                "lints changed",
                workspace + dependency + lints.replace("deny", "warn") + profile,
                True,
                frozenset(),
            ),
        ]
        for label, text, affects_all, dependencies in cases:
            with self.subTest(label):
                self.write_root(text)
                impact = pv.root_manifest_impact(self.root, self.commit())
                self.assertEqual(impact.affects_all, affects_all)
                self.assertEqual(impact.dependencies, dependencies)


class HighestVersionTagTests(unittest.TestCase):
    def test_picks_highest_semver_for_prefix(self):
        cases = [
            (["qol-tray-v3.16.0"], "qol-tray-v", "qol-tray-v3.16.0"),
            (["qol-tray-v3.9.0", "qol-tray-v3.16.0", "qol-tray-v3.10.1"], "qol-tray-v", "qol-tray-v3.16.0"),
            ([], "qol-tray-v", None),
            (["qol-alt-tab-v1.0.0"], "qol-tray-v", None),
            (["qol-tray-v3.16.0", "qol-tray-vbogus"], "qol-tray-v", "qol-tray-v3.16.0"),
        ]
        for tags, prefix, expected in cases:
            self.assertEqual(pv.highest_version_tag(tags, prefix), expected, f"tags={tags}")


class SelectionMatchesTests(unittest.TestCase):
    def test_matches_id_and_short_name_forms(self):
        cases = [
            ("qol-lights", "qol-lights", True),
            ("qol-lights", "lights", True),
            ("qol-lights", "plugin-lights", True),
            ("qol-lights", "qol-shot", False),
            ("plugin-lights", "lights", True),
            ("lights", "qol-lights", True),
            ("lights", "qol-shot", False),
        ]
        for plugin_id, selected, expected in cases:
            with self.subTest(plugin_id=plugin_id, selected=selected):
                self.assertEqual(pv.selection_matches(plugin_id, selected), expected)


class ReservedPluginIdsTests(unittest.TestCase):
    def test_auto_excluded_derives_from_qol_conventions(self):
        self.assertEqual(pv.auto_excluded_plugin_ids(), {"qol-template"})


class SquashMergeBumpTests(unittest.TestCase):
    SQUASH = pv.Commit(
        sha="1ef92dee2",
        subject="Launcher and settings marks from one drawn set (#40)",
        body="* feat(launcher): give every entry a drawn mark\n\nDetail.\n\n* fix(settings): align the rail",
    )

    def test_squashed_feature_is_releasable_and_bumps_minor(self):
        self.assertTrue(pv.is_releasable_commit(self.SQUASH))
        self.assertEqual(pv.detect_bump([self.SQUASH]), "minor")

    def test_squashed_breaking_change_bumps_major(self):
        commit = pv.Commit(sha="a", subject="Rework the protocol (#9)", body="* feat(peers)!: drop v1")
        self.assertEqual(pv.detect_bump([commit]), "major")

    def test_prose_bullets_do_not_release(self):
        commit = pv.Commit(sha="b", subject="Tidy notes (#10)", body="* reworded the intro\n* docs: typo")
        self.assertFalse(pv.is_releasable_commit(commit))

    def test_fix_subject_stays_patch(self):
        commit = pv.Commit(sha="c", subject="fix(peers): close gracefully", body="")
        self.assertEqual(pv.detect_bump([commit]), "patch")


class RevertReleaseTests(unittest.TestCase):
    def test_a_revert_releases_a_patch(self):
        cases = [
            ("revert(alpha): undo the cache", True, "patch"),
            ('Revert "fix(alpha): cache" (#130)', True, "patch"),
            ('Revert "feat(alpha): cache"', True, "patch"),
            ('Revert "Revert "fix(alpha): cache" (#130)" (#131)', True, "patch"),
            ('Revert "feat(alpha)!: drop v1"', True, "patch"),
            ('Revert "chore(alpha): bump serde"', False, None),
            ("revert(alpha)!: drop v1", True, "major"),
            ("Release notes (#12)", False, None),
            ("Revert the cache", False, None),
        ]
        for subject, releasable, bump in cases:
            with self.subTest(subject=subject):
                commit = pv.Commit(sha="a", subject=subject, body="")
                self.assertEqual(pv.is_releasable_commit(commit), releasable)
                if bump:
                    self.assertEqual(pv.detect_bump([commit]), bump)


class RebuildScopeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, "init", "--quiet")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "fixture@example.invalid")
        (self.root / "Cargo.toml").write_text(
            '[workspace]\nresolver = "2"\nmembers = ["apps/*", "libs/*", "plugins/*", "tools/*"]\n\n'
            '[workspace.dependencies]\nbar = "1.0.0"\nfoo = "1.0.0"\n'
        )
        (self.root / "Cargo.lock").write_text(self.lockfile(foo="1.0.0", bar="1.0.0"))
        for lib in ("shared", "extra"):
            crate = self.root / "libs" / lib
            crate.mkdir(parents=True)
            (crate / "Cargo.toml").write_text(f'[package]\nname = "{lib}"\nversion = "0.1.0"\n')
        crates = [
            (write_plugin(self.root / "plugins", "alpha", "qol-alpha", "0.1.0", "qol-alpha"), ("shared", "extra"), "foo"),
            (write_plugin(self.root / "plugins", "beta", "qol-beta", "0.1.0", "qol-beta"), ("shared",), "bar"),
            (write_host(self.root, "apps/tray", "qol-tray", "0.1.0"), ("shared",), None),
            (write_host(self.root, "tools/cli", "qol-cli", "0.1.0"), ("shared",), None),
        ]
        for crate, libs, external in crates:
            with (crate / "Cargo.toml").open("a") as manifest:
                manifest.write("\n[dependencies]\n")
                for lib in libs:
                    manifest.write(f'{lib} = {{ path = "../../libs/{lib}" }}\n')
                if external:
                    manifest.write(f"{external} = {{ workspace = true }}\n")
        self.commit("feat: baseline")
        for unit in ("qol-alpha", "qol-beta", "qol-tray"):
            git(self.root, "tag", f"{unit}-v0.1.0")

    def tearDown(self):
        self.tmp.cleanup()

    @staticmethod
    def lockfile(**versions: str) -> str:
        return "version = 4\n" + "".join(
            f'\n[[package]]\nname = "{name}"\nversion = "{version}"\n'
            for name, version in sorted(versions.items())
        )

    def commit(self, subject: str, *paths: str, body: str = "") -> str:
        for path in paths:
            target = self.root / path
            target.write_text(target.read_text() + "\n# edit\n" if target.exists() else "edit\n")
        git(self.root, "add", ".")
        git(self.root, "commit", "--quiet", "-m", subject, *(["-m", body] if body else []))
        return git(self.root, "rev-parse", "HEAD")

    def plans(self, selected: str | None = None) -> dict[str, "pv.ReleasePlan"]:
        return {plan.unit.id: plan for plan in pv.compute_plans(self.root, selected)}

    def test_shared_crate_change_releases_every_dependent_unit(self):
        self.commit("fix: shared", "libs/shared/lib.rs")
        plans = self.plans()
        self.assertEqual(sorted(plans), ["qol-alpha", "qol-beta", "qol-tray"])
        self.assertEqual({plan.new_version for plan in plans.values()}, {"0.1.1"})

    def test_global_build_config_rebuilds_every_unit(self):
        self.commit("fix: toolchain", "rust-toolchain.toml")
        self.assertEqual(sorted(self.plans()), ["qol-alpha", "qol-beta", "qol-tray"])

    def test_the_scope_picks_which_dependents_of_a_shared_crate_release(self):
        cases = [
            ("fix(alpha): shared", ["libs/shared/lib.rs"], "", ["qol-alpha"]),
            ("fix(qol-beta): shared", ["libs/shared/lib.rs"], "", ["qol-beta"]),
            ("fix(tray): shared", ["libs/shared/lib.rs"], "", ["qol-tray"]),
            ("fix(shared): shared", ["libs/shared/lib.rs"], "", ["qol-alpha", "qol-beta", "qol-tray"]),
            ("fix(alpha,beta): shared", ["libs/shared/lib.rs"], "", ["qol-alpha", "qol-beta"]),
            ("fix(plugins): shared", ["libs/shared/lib.rs"], "", ["qol-alpha", "qol-beta", "qol-tray"]),
            ("fix: shared", ["libs/shared/lib.rs"], "", ["qol-alpha", "qol-beta", "qol-tray"]),
            ("fix(cli): shared", ["libs/shared/lib.rs"], "", ["qol-alpha", "qol-beta", "qol-tray"]),
            ("fix(alpha,cli): shared", ["libs/shared/lib.rs"], "", ["qol-alpha"]),
            ("fix(alpha): toolchain", ["rust-toolchain.toml"], "", ["qol-alpha", "qol-beta", "qol-tray"]),
            ("fix(alpha): beta too", ["libs/shared/lib.rs", "plugins/beta/lib.rs"], "", ["qol-alpha", "qol-beta"]),
            ("fix(beta): extra", ["libs/extra/lib.rs"], "", ["qol-alpha"]),
            ("fix(alpha): a (#5)", ["libs/shared/lib.rs"], "* fix(alpha): a\n\n* refactor(shared): b", ["qol-alpha"]),
            ("fix(alpha): a (#6)", ["libs/shared/lib.rs"], "* fix(alpha): a\n\n* fix(shared): b", ["qol-alpha"]),
            ("fix(alpha): a (#7)", ["libs/shared/lib.rs"], "* fix(alpha): a\n\n* fix: b", ["qol-alpha"]),
            ('Revert "fix(alpha): shared" (#9)', ["libs/shared/lib.rs"], "", ["qol-alpha"]),
            ("revert(beta): shared", ["libs/shared/lib.rs"], "", ["qol-beta"]),
        ]
        for subject, paths, body, released in cases:
            with self.subTest(subject=subject, body=body):
                base = git(self.root, "rev-parse", "HEAD")
                try:
                    self.commit(subject, *paths, body=body)
                    self.assertEqual(sorted(self.plans()), released)
                finally:
                    git(self.root, "reset", "--quiet", "--hard", base)

    def bump(self, plugin_dir: str, version: str) -> None:
        crate = self.root / "plugins" / plugin_dir
        pv.update_table_version(crate / "Cargo.toml", "package", version)
        pv.update_table_version(crate / "plugin.toml", "plugin", version)
        self.commit("chore(plugins): bump plugin versions")

    def test_a_failed_candidate_is_retried_at_its_untagged_version(self):
        self.commit("fix(alpha): a", "plugins/alpha/lib.rs")
        self.bump("alpha", "0.1.1")
        plan = self.plans()["qol-alpha"]
        self.assertEqual(
            (plan.old_version, plan.new_version, plan.tag), ("0.1.1", "0.1.1", "qol-alpha-v0.1.1")
        )
        self.assertFalse(pv.apply_plans(self.root, [plan]))

    def lanes(self):
        (self.root / ".github" / "workflows").mkdir(parents=True)
        self.commit("ci(ci): release lanes", ".github/workflows/release-lane.yml")

    def assigned_to_a_lane(self):
        self.lanes()
        self.commit("fix(alpha): a", "plugins/alpha/lib.rs")
        self.bump("alpha", "0.1.1")
        return git(self.root, "rev-parse", "HEAD")

    def alpha_version(self, failed=lambda sha, tag: False, selected=None):
        plans = {plan.unit.id: plan for plan in pv.compute_plans(self.root, selected, failed)}
        return plans["qol-alpha"].new_version if "qol-alpha" in plans else None

    def test_a_version_a_lane_is_building_is_not_planned_again(self):
        self.assigned_to_a_lane()
        self.assertIsNone(self.alpha_version())
        self.commit("chore(alpha): a note", "plugins/alpha/note.rs")
        self.assertIsNone(self.alpha_version())

    def test_work_on_top_of_an_untagged_lane_version_takes_the_next_one(self):
        cases = [("fix(alpha): b", "0.1.2"), ("feat(alpha): b", "0.2.0")]
        self.assigned_to_a_lane()
        for subject, expected in cases:
            with self.subTest(subject=subject):
                base = git(self.root, "rev-parse", "HEAD")
                self.commit(subject, "plugins/alpha/more.rs")
                self.assertEqual(self.alpha_version(), expected)
                git(self.root, "reset", "--quiet", "--hard", base)

    def test_a_failed_lane_is_replaced_by_the_next_commit_of_any_type(self):
        bump = self.assigned_to_a_lane()
        asked = []

        def failed(sha, tag):
            asked.append((sha, tag))
            return True

        self.assertIsNone(self.alpha_version(failed))
        self.commit("chore(alpha): repair the build", "plugins/alpha/build.rs")
        self.assertEqual(self.alpha_version(failed), "0.1.2")
        self.assertIn((bump, "qol-alpha-v0.1.1"), asked)

    def test_a_tagged_version_with_a_failed_lane_takes_a_patch_on_any_commit(self):
        bump = self.assigned_to_a_lane()
        git(self.root, "tag", "qol-alpha-v0.1.1")
        self.commit("chore(alpha): repair the build", "plugins/alpha/build.rs")
        self.assertIsNone(self.alpha_version())
        self.assertEqual(self.alpha_version(lambda sha, tag: (sha, tag) == (bump, "qol-alpha-v0.1.1")), "0.1.2")

    def test_a_selected_unit_still_retries_its_untagged_version(self):
        self.assigned_to_a_lane()
        self.assertEqual(self.alpha_version(selected="qol-alpha"), "0.1.1")

    def test_a_number_written_by_hand_is_still_released_as_written(self):
        self.lanes()
        self.commit("fix(alpha): a", "plugins/alpha/lib.rs")
        crate = self.root / "plugins" / "alpha"
        pv.update_table_version(crate / "Cargo.toml", "package", "0.3.0")
        pv.update_table_version(crate / "plugin.toml", "plugin", "0.3.0")
        self.commit("chore(alpha): prepare 0.3.0")
        self.assertEqual(self.alpha_version(), "0.3.0")

    def test_only_a_failure_of_that_tag_counts(self):
        rows = (
            "qol/release-candidate/qol-alpha-v0.1.1/linux\tsuccess\t2026-01-01T00:00:00Z\n"
            "qol/release-candidate/qol-alpha-v0.1.1/macos\tfailure\t2026-01-01T00:00:00Z\n"
            "qol/release-candidate/qol-beta-v0.1.1/linux\tfailure\t2026-01-01T00:00:00Z\n"
        )
        cases = [
            ("qol-alpha-v0.1.1", rows, True),
            ("qol-alpha-v0.1.2", rows, False),
            ("qol-alpha-v0.1.1", rows + "qol/release-candidate/qol-alpha-v0.1.1/macos\tsuccess\t2026-01-02T00:00:00Z\n", False),
        ]
        for tag, output, expected in cases:
            with self.subTest(tag=tag, expected=expected):
                result = subprocess.CompletedProcess(args=[], returncode=0, stdout=output, stderr="")
                with patch.dict(os.environ, {"GITHUB_REPOSITORY": "o/r"}), patch.object(pv.subprocess, "run", return_value=result):
                    self.assertEqual(pv.release_failed("a" * 40, tag), expected)

    def test_unreadable_statuses_stop_the_plan(self):
        result = subprocess.CompletedProcess(args=[], returncode=1, stdout="", stderr="HTTP 403")
        with patch.dict(os.environ, {"GITHUB_REPOSITORY": "o/r"}), patch.object(pv.subprocess, "run", return_value=result):
            with self.assertRaisesRegex(RuntimeError, "403"):
                pv.release_failed("a" * 40, "qol-alpha-v0.1.1")

    def test_a_version_tagged_off_main_is_skipped(self):
        git(self.root, "checkout", "--quiet", "-b", "abandoned")
        self.commit("fix(alpha): abandoned", "plugins/alpha/lib.rs")
        git(self.root, "tag", "qol-alpha-v0.1.1")
        git(self.root, "checkout", "--quiet", "-")
        self.commit("fix(alpha): a", "plugins/alpha/lib.rs")
        plan = self.plans()["qol-alpha"]
        self.assertEqual((plan.old_version, plan.new_version), ("0.1.0", "0.1.2"))

    def test_each_bumped_dependency_releases_the_units_it_reaches_outside_the_scope(self):
        manifest = (self.root / "Cargo.toml").read_text()
        cases = [
            ("fix(alpha): bump foo", "Cargo.lock", self.lockfile(foo="1.0.1", bar="1.0.0"), ["qol-alpha"]),
            ("fix(alpha): bump both", "Cargo.lock", self.lockfile(foo="1.0.1", bar="1.0.1"), ["qol-alpha", "qol-beta"]),
            ("fix(alpha): bump both", "Cargo.toml", manifest.replace('"1.0.0"', '"1.0.1"'), ["qol-alpha", "qol-beta"]),
            (
                "perf(alpha): profile",
                "Cargo.toml",
                manifest + '\n[profile.release]\nlto = "thin"\n',
                ["qol-alpha", "qol-beta", "qol-tray"],
            ),
        ]
        for subject, path, text, released in cases:
            with self.subTest(subject=subject, path=path):
                base = git(self.root, "rev-parse", "HEAD")
                try:
                    (self.root / path).write_text(text)
                    self.commit(subject)
                    self.assertEqual(sorted(self.plans()), released)
                finally:
                    git(self.root, "reset", "--quiet", "--hard", base)


class ScopePackagesTests(unittest.TestCase):
    SCOPES = {"alpha": {"qol-alpha"}, "beta": {"qol-beta"}, "cli": set()}

    def test_the_subject_scope_names_the_packages(self):
        cases = [
            ("fix(alpha): a", "", {"qol-alpha"}),
            ("feat(alpha)!: a", "", {"qol-alpha"}),
            ("Fix(Alpha, Beta): a", "", {"qol-alpha", "qol-beta"}),
            ("chore(alpha): a", "", {"qol-alpha"}),
            ("fix(alpha): a (#5)", "* fix(beta): b\n\n* fix: c", {"qol-alpha"}),
            ("fix(alpha,cli): a", "", {"qol-alpha"}),
            ("fix(alpha,gamma): a", "", None),
            ("fix(cli): a", "", None),
            ("fix(): a", "", None),
            ("fix: a", "", None),
            ("Launcher marks from one drawn set (#40)", "* feat(alpha): a", None),
            ('Revert "fix(alpha): a" (#9)', "", {"qol-alpha"}),
            ('Revert "Revert "fix(beta): a""', "", {"qol-beta"}),
            ("revert(beta): a", "", {"qol-beta"}),
            ('Revert "fix: a"', "", None),
        ]
        for subject, body, named in cases:
            with self.subTest(subject=subject, body=body):
                commit = pv.Commit(sha="a", subject=subject, body=body)
                self.assertEqual(pv.scope_packages(commit, self.SCOPES), named)


class MemberScopeTests(unittest.TestCase):
    def test_member_scopes_follow_the_commit_hook_vocabulary(self):
        packages = {
            name: pv.Package(
                name=name,
                directory=Path("/x"),
                rel_dir=rel_dir,
                manifest=Path("/x/Cargo.toml"),
                deps=set(),
                external_deps=set(),
            )
            for name, rel_dir in [
                ("qol-tray", "apps/tray"),
                ("qol-gpui", "libs/gpui"),
                ("qol-color", "libs/qol-color"),
                ("qol-apps", "libs/apps"),
                ("qol-workspace", "libs/workspace"),
                ("plugin-example", "plugins/plugin-example"),
            ]
        }
        self.assertEqual(
            pv.member_scopes(packages),
            {
                "qol-tray": {"qol-tray"},
                "tray": {"qol-tray"},
                "qol-gpui": {"qol-gpui"},
                "gpui": {"qol-gpui"},
                "qol-color": {"qol-color"},
                "color": {"qol-color"},
                "qol-apps": {"qol-apps"},
                "qol-workspace": {"qol-workspace"},
                "plugin-example": {"plugin-example"},
                "example": {"plugin-example"},
            },
        )

    def test_the_planner_narrows_on_every_member_scope_the_commit_hook_accepts(self):
        root = Path(__file__).resolve().parents[3]

        def hook(command: str) -> set[str]:
            return set(
                subprocess.run(
                    ["bash", "-c", f". .githooks/commit-msg-lib.sh && {command}"],
                    cwd=root,
                    capture_output=True,
                    text=True,
                    check=True,
                ).stdout.split()
            )

        accepted = hook('qol_derive_scopes "$PWD"')
        umbrellas = hook('qol_member_patterns Cargo.toml | sed "s,/.*,," && printf "%s\\n" $QOL_UMBRELLA_EXTRA')
        scopes = set(pv.member_scopes(pv.load_packages(root)))
        self.assertEqual(accepted - scopes, umbrellas)
        self.assertFalse(scopes & umbrellas)


if __name__ == "__main__":
    unittest.main()
