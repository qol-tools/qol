import importlib.util
import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
_SPEC = importlib.util.spec_from_file_location(
    "release_candidate", SCRIPTS / "release_candidate.py"
)
rc = importlib.util.module_from_spec(_SPEC)
sys.modules["release_candidate"] = rc
_SPEC.loader.exec_module(rc)


def write_plugin(
    root: Path,
    directory: str,
    plugin_id: str,
    version: str,
    platforms: list[str],
):
    crate = root / "plugins" / directory
    crate.mkdir(parents=True)
    platform_values = ", ".join(f'"{platform}"' for platform in platforms)
    (crate / "plugin.toml").write_text(
        f'[plugin]\nid = "{plugin_id}"\nname = "Fixture"\ndescription = ""\n'
        f'version = "{version}"\nplatforms = [{platform_values}]\n'
    )
    (crate / "Cargo.toml").write_text(
        f'[package]\nname = "{directory}-package"\nversion = "{version}"\n'
    )


def write_host(root: Path, version: str):
    crate = root / "apps/tray"
    crate.mkdir(parents=True)
    (crate / "Cargo.toml").write_text(
        f'[package]\nname = "qol-tray"\nversion = "{version}"\n'
    )


def write_tray_workspace(root: Path):
    (root / "Cargo.toml").write_text('[workspace]\nmembers = ["apps/*"]\n')
    crate = root / "apps/tray"
    crate.mkdir(parents=True)
    (crate / "Cargo.toml").write_text(
        '[package]\nname = "qol-tray"\n[package.metadata.deb]\nassets = ['
        '["target/release/qol-tray", "usr/bin/", "755"], '
        '["target/release/qol-resident-policy", "usr/lib/qol-tray/", "755"]]\n'
    )


class ReleaseTagTests(unittest.TestCase):
    def test_parses_host_and_plugin_tags(self):
        tags = rc.parse_release_tags(
            "qol-alt-tab-v1.2.3 qol-tray-v3.41.1"
        )

        self.assertEqual(
            [(tag.unit_id, tag.version) for tag in tags],
            [("qol-alt-tab", "1.2.3"), ("qol-tray", "3.41.1")],
        )

    def test_rejects_invalid_and_duplicate_tags(self):
        cases = [
            "qol-alt-tab-v1.2",
            "qol-alt-tab-v1.2.3;touch-pwned",
            "qol-alt-tab-v1.2.3 qol-alt-tab-v1.2.3",
        ]
        for value in cases:
            with self.subTest(value=value):
                with self.assertRaises(ValueError):
                    rc.parse_release_tags(value)


class CandidatePlanTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)

    def tearDown(self):
        self.temp.cleanup()

    def test_derives_plugin_targets_and_host_from_candidate_tree(self):
        write_plugin(
            self.root,
            "fixture",
            "plugin-fixture",
            "1.2.3",
            ["linux", "macos"],
        )
        write_host(self.root, "3.41.1")
        tags = rc.parse_release_tags(
            "plugin-fixture-v1.2.3 qol-tray-v3.41.1"
        )

        plan = rc.candidate_plan(self.root, tags)

        self.assertTrue(plan["has_plugins"])
        self.assertTrue(plan["has_qol_tray"])
        self.assertEqual(plan["qol_tray_tag"], "qol-tray-v3.41.1")
        matrix = plan["plugin_matrix"]["include"]
        self.assertEqual(
            [(row["os"], row["target"]) for row in matrix],
            [
                ("ubuntu-24.04", "x86_64-unknown-linux-gnu"),
                ("macos-26-intel", "aarch64-apple-darwin"),
                ("macos-26-intel", "x86_64-apple-darwin"),
            ],
        )
        plugins = [plugin for row in matrix for plugin in row["plugins"]]
        self.assertEqual(len(plugins), 3)
        self.assertEqual(
            {plugin["package"] for plugin in plugins}, {"fixture-package"}
        )
        self.assertEqual(
            {plugin["tag"] for plugin in plugins}, {"plugin-fixture-v1.2.3"}
        )
        self.assertEqual(
            {plugin["bin_name"] for plugin in plugins}, {"fixture-package"}
        )

    def test_plugins_of_one_target_share_one_build_row(self):
        write_plugin(self.root, "first", "plugin-first", "1.0.0", ["linux", "macos"])
        write_plugin(self.root, "second", "plugin-second", "2.0.0", ["linux"])
        tags = rc.parse_release_tags("plugin-first-v1.0.0 plugin-second-v2.0.0")

        matrix = rc.candidate_plan(self.root, tags)["plugin_matrix"]["include"]

        self.assertEqual(
            [
                (row["target"], [plugin["tag"] for plugin in row["plugins"]])
                for row in matrix
            ],
            [
                ("x86_64-unknown-linux-gnu", ["plugin-first-v1.0.0", "plugin-second-v2.0.0"]),
                ("aarch64-apple-darwin", ["plugin-first-v1.0.0"]),
                ("x86_64-apple-darwin", ["plugin-first-v1.0.0"]),
            ],
        )
        self.assertEqual(
            rc.target_plugins({"plugin_matrix": {"include": matrix}}, "aarch64-apple-darwin"),
            matrix[1]["plugins"],
        )
        with self.assertRaisesRegex(ValueError, "no plugin candidate builds"):
            rc.target_plugins({"plugin_matrix": {"include": matrix}}, "x86_64-pc-windows-msvc")

    def test_rejects_host_manifest_version_mismatch(self):
        write_host(self.root, "3.41.0")
        tags = rc.parse_release_tags("qol-tray-v3.41.1")

        with self.assertRaisesRegex(ValueError, "tag expects version"):
            rc.candidate_plan(self.root, tags)


def write_build_report(directory: Path, kind, package, target, status="pass"):
    directory.mkdir(parents=True)
    (directory / "release-build-report.json").write_text(
        json.dumps(
            {
                "name": "release-build",
                "status": status,
                "inputs": {"kind": kind, "package": package, "target": target},
            }
        )
    )


class CandidateBuildGateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        write_plugin(self.root, "fixture", "plugin-fixture", "1.2.3", ["linux", "macos"])
        write_host(self.root, "3.41.1")
        self.tags = rc.parse_release_tags("plugin-fixture-v1.2.3 qol-tray-v3.41.1")
        self.plan = rc.candidate_plan(self.root, self.tags)
        self.reports = self.root / "candidates"

    def tearDown(self):
        self.temp.cleanup()

    def write_every_build(self, skip=None, failed=None):
        builds = [
            ("plugin", "fixture-package", target)
            for target in (
                "x86_64-unknown-linux-gnu",
                "aarch64-apple-darwin",
                "x86_64-apple-darwin",
            )
        ] + [(kind, None, None) for kind in rc.HOST_BUILD_KINDS]
        for index, build in enumerate(builds):
            if build == skip:
                continue
            status = "failed" if build == failed else "pass"
            write_build_report(self.reports / f"candidate-{index}", *build, status)

    def test_every_planned_target_with_a_passing_build_attests(self):
        self.write_every_build()

        rc.require_candidate_builds(self.plan, self.reports)

    def test_a_skipped_or_failed_candidate_refuses_the_attestation(self):
        cases = [
            {"skip": ("plugin", "fixture-package", "x86_64-apple-darwin")},
            {"skip": ("qol-tray-windows", None, None)},
            {"failed": ("plugin", "fixture-package", "aarch64-apple-darwin")},
        ]
        for case in cases:
            with self.subTest(case=case):
                with tempfile.TemporaryDirectory() as reports:
                    self.reports = Path(reports) / "candidates"
                    self.write_every_build(**case)
                    with self.assertRaisesRegex(RuntimeError, "no passing candidate build"):
                        rc.require_candidate_builds(self.plan, self.reports)

    def test_no_reports_at_all_refuses_the_attestation(self):
        with self.assertRaisesRegex(RuntimeError, "plugin/fixture-package/x86_64-unknown-linux-gnu"):
            rc.require_candidate_builds(self.plan, self.root / "missing")

    @patch.object(rc, "gh_json")
    def test_attest_posts_nothing_without_every_candidate_build(self, gh_json):
        plan_report = self.root / "plan.json"
        plan_report.write_text(json.dumps({"artifacts": {"plan": self.plan}}))
        self.write_every_build(skip=("qol-tray-linux", None, None))
        args = rc.build_parser().parse_args(
            [
                "attest",
                "--repo", "qol-tools/qol",
                "--sha", "a" * 40,
                "--tags", "plugin-fixture-v1.2.3 qol-tray-v3.41.1",
                "--target-url", "https://github.com/qol-tools/qol/actions/runs/42",
                "--plan", str(plan_report),
                "--build-reports", str(self.reports),
            ]
        )

        with self.assertRaisesRegex(RuntimeError, "qol-tray-linux"):
            args.handler(args)
        gh_json.assert_not_called()

    @patch.object(rc, "gh_json")
    def test_attest_refuses_a_plan_for_other_tags(self, gh_json):
        plan_report = self.root / "plan.json"
        plan_report.write_text(json.dumps({"artifacts": {"plan": self.plan}}))
        self.write_every_build()
        args = rc.build_parser().parse_args(
            [
                "attest",
                "--repo", "qol-tools/qol",
                "--sha", "a" * 40,
                "--tags", "plugin-fixture-v1.2.3",
                "--target-url", "https://github.com/qol-tools/qol/actions/runs/42",
                "--plan", str(plan_report),
                "--build-reports", str(self.reports),
            ]
        )

        with self.assertRaisesRegex(RuntimeError, "candidate plan covers"):
            args.handler(args)
        gh_json.assert_not_called()


class ReleaseFilesTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        write_plugin(self.root, "fixture", "plugin-fixture", "1.2.3", ["linux", "windows"])
        self.tag = rc.parse_release_tags("plugin-fixture-v1.2.3")[0]
        self.files = self.root / "release_files"
        self.files.mkdir()

    def tearDown(self):
        self.temp.cleanup()

    def test_every_target_binary_must_come_from_the_candidate_run(self):
        (self.files / "plugin-fixture-linux-x86_64").write_text("elf")

        with self.assertRaisesRegex(RuntimeError, "plugin-fixture-windows-x86_64.exe"):
            rc.require_release_files(self.root, self.tag, self.files)

        (self.files / "plugin-fixture-windows-x86_64.exe").write_text("pe")
        self.assertEqual(
            rc.require_release_files(self.root, self.tag, self.files),
            ["plugin-fixture-linux-x86_64", "plugin-fixture-windows-x86_64.exe"],
        )


SOURCE_PATHS = dict(zip(("core", *rc.platforms.PLATFORMS), rc.SOURCE_WORKFLOWS))


def source_run(key: str, sha: str, run_id: int, conclusion: str | None = "success", **changes) -> dict:
    return {
        "id": run_id,
        "path": SOURCE_PATHS[key],
        "event": "push",
        "status": "completed",
        "head_sha": sha,
        "conclusion": conclusion,
        "html_url": f"https://example.invalid/{run_id}",
        **changes,
    }


def platform_jobs(platform: str, check="success", work="success", trusted="skipped", reused="skipped", plan="success") -> list[dict]:
    steps = [
        {"name": rc.platforms.WORK_STEP, "conclusion": work},
        {"name": rc.platforms.TRUSTED_STEP, "conclusion": trusted},
        {"name": rc.platforms.REUSED_STEP, "conclusion": reused},
    ]
    return [
        {"name": f"{platform} / plan", "conclusion": plan, "steps": steps},
        {"name": f"{platform} / lint + test", "conclusion": check},
    ]


class FakeActions:
    def __init__(self):
        self.runs: dict[tuple[str, str], dict[str, dict]] = {}
        self.jobs: dict[int, list[dict]] = {}
        self.batch_checks: list[dict] = []
        self.calls: list[list[str]] = []

    def add(self, sha: str, key: str, run_id: int, jobs=None, event="push", **changes) -> None:
        self.runs.setdefault((sha, event), {})[key] = source_run(key, sha, run_id, event=event, **changes)
        self.jobs[run_id] = jobs if jobs is not None else (platform_jobs(key) if key != "core" else [])

    def green(self, sha: str, event="push", first=40) -> None:
        for offset, key in enumerate(SOURCE_PATHS):
            self.add(sha, key, first + offset, event=event)

    def __call__(self, args: list[str]) -> object:
        self.calls.append(args)
        path = next(arg for arg in args if arg.lstrip("/").startswith("repos/")).lstrip("/")
        fields = dict(arg.split("=", 1) for arg in args if "=" in arg)
        if path.endswith("/actions/runs"):
            return {"workflow_runs": list(self.runs.get((fields["head_sha"], fields["event"]), {}).values())}
        if path.endswith("/jobs"):
            return {"jobs": self.jobs[int(path.split("/")[-2])]}
        if path.endswith("/check-runs"):
            return {"check_runs": self.batch_checks}
        run_id = int(path.rsplit("/", 1)[1])
        return next(run for runs in self.runs.values() for run in runs.values() if run["id"] == run_id)


class SourceCiTests(unittest.TestCase):
    sha = "a" * 40
    parent = "b" * 40

    def evidence(self, fake: FakeActions, run_id: int | None = None) -> dict:
        with patch.object(rc, "gh_json", fake):
            return rc.source_ci_evidence("qol-tools/qol", self.sha, Path("/repo"), run_id=run_id)

    def green(self) -> FakeActions:
        fake = FakeActions()
        fake.green(self.sha)
        return fake

    def reused(self) -> FakeActions:
        fake = self.green()
        fake.jobs[41] = platform_jobs("linux", check="skipped", reused="success")
        fake.green(self.sha, event="merge_group", first=30)
        fake.batch_checks = [{"conclusion": "success"}]
        return fake

    def test_requires_every_workflow_green_on_the_exact_commit(self):
        for key, path in SOURCE_PATHS.items():
            for broken in [None, "failure", "cancelled", "skipped"]:
                with self.subTest(key=key, broken=broken):
                    fake = self.green()
                    fake.runs[(self.sha, "push")][key]["conclusion"] = broken
                    with self.assertRaisesRegex(RuntimeError, re.escape(path)):
                        self.evidence(fake)
            with self.subTest(key=key, broken="missing"):
                fake = self.green()
                del fake.runs[(self.sha, "push")][key]
                with self.assertRaisesRegex(RuntimeError, re.escape(path)):
                    self.evidence(fake)

    def test_a_green_platform_run_must_have_tested_its_platform(self):
        cases = [
            ("lint and test passed", platform_jobs("macos"), True),
            ("the platform had no work", platform_jobs("macos", check="skipped", work="skipped"), True),
            ("lint and test skipped with work", platform_jobs("macos", check="skipped"), False),
            ("no jobs", [], False),
            ("another platform's jobs", platform_jobs("linux"), False),
            ("no plan", platform_jobs("macos", check="skipped", work="skipped")[1:], False),
            ("the plan failed", platform_jobs("macos", check="skipped", work="skipped", plan="failure"), False),
        ]
        for name, jobs, accepted in cases:
            with self.subTest(name=name):
                fake = self.green()
                fake.jobs[42] = jobs
                if accepted:
                    self.assertEqual(self.evidence(fake)["id"], 40)
                    continue
                with self.assertRaisesRegex(RuntimeError, "did not test macos"):
                    self.evidence(fake)

    def test_trigger_reads_the_exact_run_first(self):
        fake = self.green()

        evidence = self.evidence(fake, run_id=42)

        self.assertEqual((evidence["id"], evidence["ci_sha"]), (40, self.sha))
        self.assertEqual(fake.calls[0], ["--method", "GET", "/repos/qol-tools/qol/actions/runs/42"])

    def test_landed_push_uses_the_merge_queue_run_it_reused(self):
        fake = self.reused()

        self.assertEqual(self.evidence(fake, run_id=40)["ci_sha"], self.sha)
        asked = [call for call in fake.calls if "event=merge_group" in call]
        self.assertEqual(len(asked), 1)
        self.assertIn(f"head_sha={self.sha}", asked[0])

    def test_a_queue_run_that_trusted_the_pull_request_counts(self):
        fake = self.reused()
        fake.jobs[31] = platform_jobs("linux", check="skipped", trusted="success")

        self.assertEqual(self.evidence(fake)["id"], 40)

    def test_landed_push_rejects_a_missing_or_incomplete_queue_run(self):
        def missing(fake):
            del fake.runs[(self.sha, "merge_group")]["linux"]

        cases = [
            ("no linux run", missing, "reused a merge queue verdict"),
            (
                "a failed linux run",
                lambda f: f.runs[(self.sha, "merge_group")]["linux"].__setitem__("conclusion", "failure"),
                "reused a merge queue verdict",
            ),
            (
                "a run that skipped its checks without trust",
                lambda f: f.jobs.__setitem__(31, platform_jobs("linux", check="skipped")),
                "did not test linux",
            ),
            ("a run with no jobs", lambda f: f.jobs.__setitem__(31, []), "did not test linux"),
        ]
        for name, change, message in cases:
            with self.subTest(name=name):
                fake = self.reused()
                change(fake)
                with self.assertRaisesRegex(RuntimeError, message):
                    self.evidence(fake)

    def test_a_reused_verdict_needs_the_batch_release_build_check(self):
        for checks in [[], [{"conclusion": "failure"}]]:
            with self.subTest(checks=checks):
                fake = self.reused()
                fake.batch_checks = checks
                with self.assertRaisesRegex(RuntimeError, "no batch release build covered"):
                    self.evidence(fake)
        fake = self.reused()
        self.evidence(fake)
        self.assertIn("check_name=batch release build", fake.calls[-1])

    def test_skipped_checks_count_as_reuse_only_beside_the_reuse_step(self):
        reused = platform_jobs("linux", check="skipped", reused="success")
        cases = [
            (reused, True),
            (reused[1:], False),
            (platform_jobs("linux", check="skipped"), False),
            (platform_jobs("linux", check="skipped", reused="success", plan="failure"), False),
            (platform_jobs("linux", reused="success"), False),
        ]
        for jobs, expected in cases:
            with self.subTest(jobs=jobs):
                self.assertEqual(rc.reused_queue_verdict(jobs, "linux"), expected)

    def test_trigger_accepts_each_source_workflow_and_nothing_else(self):
        for key in SOURCE_PATHS:
            with self.subTest(key=key):
                rc.require_triggered_provenance(source_run(key, self.sha, 42), 42, self.sha)
        cases = [
            ("id", 41),
            ("path", ".github/workflows/release.yml"),
            ("path", ".github/workflows/platform-ci.yml"),
            ("event", "workflow_dispatch"),
            ("status", "in_progress"),
            ("head_sha", "b" * 40),
            ("conclusion", "failure"),
        ]
        for name, value in cases:
            with self.subTest(name=name, value=value):
                run = {**source_run("linux", self.sha, 42), name: value}
                with self.assertRaisesRegex(RuntimeError, "invalid provenance"):
                    rc.require_triggered_provenance(run, 42, self.sha)

    @patch.object(rc.plugin_version, "verified_version_bump_parent")
    def test_a_bump_commit_uses_its_verified_parent(self, verified_parent):
        verified_parent.return_value = self.parent
        for skipped_keys in [tuple(SOURCE_PATHS), ()]:
            with self.subTest(skipped_runs=len(skipped_keys)):
                fake = FakeActions()
                for offset, key in enumerate(skipped_keys):
                    fake.add(self.sha, key, 50 + offset, conclusion="skipped")
                fake.green(self.parent)

                evidence = self.evidence(fake)

                self.assertEqual((evidence["source_sha"], evidence["ci_sha"], evidence["id"]), (self.sha, self.parent, 40))
        verified_parent.assert_called_with(Path("/repo"), self.sha)

    @patch.object(rc.plugin_version, "verified_version_bump_parent")
    def test_unfinished_or_failed_exact_ci_never_falls_back(self, verified_parent):
        for conclusion in [None, "failure", "success"]:
            with self.subTest(conclusion=conclusion):
                fake = FakeActions()
                fake.add(self.sha, "linux", 50, conclusion=conclusion)
                fake.green(self.parent)
                with self.assertRaisesRegex(RuntimeError, "CI has not succeeded"):
                    self.evidence(fake)
        verified_parent.assert_not_called()


class NewestSourceTests(unittest.TestCase):
    SOURCE = "a" * 40
    HEAD = "b" * 40

    def runs(self, **changes: str | None) -> dict[str, dict]:
        runs = {key: source_run(key, self.HEAD, 9 + offset) for offset, key in enumerate(SOURCE_PATHS)}
        for key, conclusion in changes.items():
            runs[key]["conclusion"] = conclusion
        return runs

    @patch.object(rc, "source_runs")
    def test_a_run_releases_mains_head_once_every_platform_passed_it(self, source_runs):
        skipped = dict.fromkeys(SOURCE_PATHS, "skipped")
        missing = {key: run for key, run in self.runs().items() if key != "windows"}
        waiting = {"sha": self.SOURCE, "run_id": 5, "superseded": True}
        same = {"sha": self.SOURCE, "run_id": 5, "superseded": False}
        at_source = {key: {**run, "head_sha": self.SOURCE} for key, run in self.runs().items()}
        cases = [
            ("source is the head and green", self.SOURCE, at_source, same),
            ("source is the head and a bump commit", self.SOURCE, self.runs(**skipped), same),
            ("source is the head and has no run", self.SOURCE, {}, same),
            (
                "source is the head and macos still runs",
                self.SOURCE,
                {**at_source, "macos": {**at_source["macos"], "conclusion": None}},
                waiting,
            ),
            ("head passed", self.HEAD, self.runs(), {"sha": self.HEAD, "run_id": 9, "superseded": False}),
            ("head still running", self.HEAD, self.runs(linux=None), waiting),
            ("a platform run is missing", self.HEAD, missing, waiting),
            ("head is a bump commit", self.HEAD, self.runs(**skipped), waiting),
            ("a platform failed", self.HEAD, self.runs(macos="failure"), waiting),
        ]
        for name, head, runs, expected in cases:
            with self.subTest(name):
                source_runs.return_value = runs
                self.assertEqual(rc.newest_source("qol-tools/qol", self.SOURCE, 5, head), expected)

    @patch.object(rc, "source_runs")
    def test_the_command_writes_the_source_for_the_later_steps(self, source_runs):
        source_runs.return_value = self.runs()
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "output"
            args = rc.build_parser().parse_args(
                [
                    "newest-source", "--repo", "qol-tools/qol", "--sha", self.SOURCE,
                    "--head", self.HEAD, "--github-output", str(output),
                ]
            )
            with patch("sys.stdout"):
                args.handler(args)
            self.assertEqual(
                output.read_text(), f"sha={self.HEAD}\nrun_id=9\nsuperseded=false\n"
            )


class AttestationTests(unittest.TestCase):
    def test_legacy_tags_without_attestations_remain_forward_only(self):
        tag = rc.parse_release_tags("qol-tray-v3.40.6")[0]

        with self.assertRaisesRegex(
            RuntimeError,
            "has no release-candidate attestation",
        ):
            rc.require_attestation(tag, [], "qol-tools/qol")

    def test_requires_latest_success_for_exact_tag_context(self):
        tag = rc.parse_release_tags("qol-tray-v3.41.1")[0]
        statuses = [
            {
                "context": rc.attestation_context(tag),
                "state": "failure",
                "created_at": "2026-07-30T10:00:00Z",
            },
            {
                "context": rc.attestation_context(tag),
                "state": "success",
                "created_at": "2026-07-30T11:00:00Z",
                "target_url": "https://github.com/qol-tools/qol/actions/runs/1",
                "creator": {"login": "github-actions[bot]"},
            },
        ]

        status = rc.require_attestation(tag, statuses, "qol-tools/qol")

        self.assertEqual(status["state"], "success")

    def test_attestation_names_the_run_that_holds_the_candidate_files(self):
        repo = "qol-tools/qol"
        cases = [
            ("https://github.com/qol-tools/qol/actions/runs/42", 42),
            ("https://github.com/qol-tools/qol/actions/runs/42/attempts/2", 42),
            ("https://github.com/other/qol/actions/runs/42", None),
            ("https://github.com/qol-tools/qol/actions/runs/", None),
        ]
        for url, expected in cases:
            with self.subTest(url=url):
                self.assertEqual(rc.attestation_run_id(url, repo), expected)

    def candidate_run(self, **changes):
        repository = {"full_name": "qol-tools/qol"}
        run = {
            "id": 77,
            "path": ".github/workflows/plugin-version.yml",
            "event": "workflow_run",
            "head_branch": "main",
            "repository": repository,
            "head_repository": repository,
        }
        return {**run, **changes}

    def test_candidate_files_come_only_from_a_versioning_run_on_main(self):
        rc.require_candidate_run(self.candidate_run(), 77, "qol-tools/qol")
        rc.require_candidate_run(
            self.candidate_run(event="workflow_dispatch"), 77, "qol-tools/qol"
        )
        cases = [
            ({"id": 78}, "id"),
            ({"path": ".github/workflows/ci.yml"}, "path"),
            ({"event": "pull_request"}, "event"),
            ({"head_branch": "feature"}, "head_branch"),
            ({"head_repository": {"full_name": "fork/qol"}}, "head_repository"),
        ]
        for changes, failed in cases:
            with self.subTest(failed=failed):
                with self.assertRaisesRegex(RuntimeError, failed):
                    rc.require_candidate_run(
                        self.candidate_run(**changes), 77, "qol-tools/qol"
                    )

    @patch.object(rc, "exact_ci_run")
    @patch.object(rc, "commit_statuses")
    def test_verify_hands_the_candidate_run_to_the_publish_job(self, statuses, exact_run):
        tag = rc.parse_release_tags("qol-tray-v3.41.1")[0]
        statuses.return_value = [
            {
                "context": rc.attestation_context(tag),
                "state": "success",
                "created_at": "2026-07-30T11:00:00Z",
                "target_url": "https://github.com/qol-tools/qol/actions/runs/77",
                "creator": {"login": "github-actions[bot]"},
            }
        ]
        exact_run.return_value = self.candidate_run()
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "github-output"
            args = rc.build_parser().parse_args(
                [
                    "verify",
                    "--repo", "qol-tools/qol",
                    "--sha", "a" * 40,
                    "--tag", tag.value,
                    "--github-output", str(output),
                ]
            )
            args.handler(args)

            self.assertEqual(output.read_text(), "run_id=77\n")

    def test_rejects_missing_failed_and_untrusted_attestations(self):
        tag = rc.parse_release_tags("qol-tray-v3.41.1")[0]
        cases = [
            [],
            [
                {
                    "context": rc.attestation_context(tag),
                    "state": "failure",
                    "created_at": "2026-07-30T11:00:00Z",
                }
            ],
            [
                {
                    "context": rc.attestation_context(tag),
                    "state": "success",
                    "created_at": "2026-07-30T11:00:00Z",
                    "target_url": "https://example.invalid/run/1",
                    "creator": {"login": "github-actions[bot]"},
                }
            ],
            [
                {
                    "context": rc.attestation_context(tag),
                    "state": "success",
                    "created_at": "2026-07-30T11:00:00Z",
                    "target_url": "https://github.com/qol-tools/qol/actions/runs/1",
                    "creator": {"login": "someone"},
                }
            ],
        ]
        for statuses in cases:
            with self.subTest(statuses=statuses):
                with self.assertRaises(RuntimeError):
                    rc.require_attestation(tag, statuses, "qol-tools/qol")

    @patch.object(rc, "gh_json")
    def test_attests_each_tag_on_the_exact_commit(self, gh_json):
        gh_json.side_effect = [{"id": 1}, {"id": 2}]
        sha = "a" * 40
        tags = rc.parse_release_tags(
            "plugin-fixture-v1.2.3 qol-tray-v3.41.1"
        )
        target_url = "https://github.com/qol-tools/qol/actions/runs/42"

        statuses = rc.attest("qol-tools/qol", sha, tags, target_url)

        self.assertEqual(statuses, [{"id": 1}, {"id": 2}])
        for call, tag in zip(gh_json.call_args_list, tags, strict=True):
            self.assertIn(
                f"context={rc.attestation_context(tag)}", call.args[0]
            )
            self.assertIn(
                f"/repos/qol-tools/qol/statuses/{sha}", call.args[0]
            )

    @patch.object(rc.subprocess, "run")
    def test_commit_statuses_reads_every_page(self, run):
        tag = rc.parse_release_tags("qol-tray-v3.41.1")[0]
        first_page = [{"context": f"other/{index}"} for index in range(100)]
        attestation = {
            "context": rc.attestation_context(tag),
            "state": "success",
            "created_at": "2026-07-30T11:00:00Z",
            "target_url": "https://github.com/qol-tools/qol/actions/runs/1",
            "creator": {"login": "github-actions[bot]"},
        }
        run.return_value = subprocess.CompletedProcess(
            args=[],
            returncode=0,
            stdout=f"{json.dumps(first_page)}\n{json.dumps([attestation])}\n",
            stderr="",
        )

        statuses = rc.commit_statuses("qol-tools/qol", "a" * 40)
        status = rc.require_attestation(tag, statuses, "qol-tools/qol")

        self.assertEqual(len(statuses), 101)
        self.assertEqual(status, attestation)
        command = run.call_args.args[0]
        self.assertIn("--paginate", command)
        self.assertNotIn("--slurp", command)


class RerunUnstartedTests(unittest.TestCase):
    NO_RUNNER = [{"message": "The job was not acquired by Runner of type hosted even after multiple attempts"}]

    def run_record(self, **changes):
        return {"status": "completed", "conclusion": "failure", "run_attempt": 1, "head_sha": "a" * 40, **changes}

    def job(self, name, conclusion="success", steps=3, runner_id=7):
        return {"id": hash(name), "name": name, "conclusion": conclusion, "steps": [{}] * steps, "runner_id": runner_id}

    def unstarted(self, name):
        return self.job(name, "cancelled", steps=0, runner_id=0)

    def plan(self, run, jobs, annotations=None, main_unmoved=True, attempt=1):
        notes = self.NO_RUNNER if annotations is None else annotations
        return rc.unstarted_rerun_plan(run, attempt, jobs, lambda job: notes, lambda: main_unmoved)

    def test_reruns_only_when_every_failed_job_never_started(self):
        macos = self.unstarted("Candidate qol-tray (macos)")
        linux = self.job("Candidate qol-tray (linux)")
        tag = self.job(rc.TAG_JOB, "skipped", steps=0, runner_id=None)
        names, reason = self.plan(self.run_record(), [linux, macos, tag])
        self.assertEqual(names, ["Candidate qol-tray (macos)"])
        self.assertIn("never started", reason)

    def test_leaves_a_run_alone_when_a_job_ran_and_failed(self):
        cases = [
            ("a build failed", self.job("Candidate qol-tray (linux)", "failure")),
            ("a running job was cancelled", self.job("Candidate qol-tray (linux)", "cancelled")),
            ("a job timed out", self.job("Candidate qol-tray (linux)", "timed_out")),
        ]
        for name, failed in cases:
            with self.subTest(name):
                names, reason = self.plan(self.run_record(), [self.unstarted("Candidate qol-tray (macos)"), failed])
                self.assertEqual(names, [])
                self.assertIn("ran and failed", reason)

    def test_a_cancel_without_githubs_no_runner_note_is_not_rerun(self):
        names, _ = self.plan(self.run_record(), [self.unstarted("Candidate qol-tray (macos)")], annotations=[])
        self.assertEqual(names, [])

    def test_reruns_at_most_twice_and_only_the_latest_failed_attempt(self):
        jobs = [self.unstarted("Candidate qol-tray (macos)")]
        cases = [
            ("first attempt", self.run_record(), 1, True),
            ("second attempt", self.run_record(run_attempt=2), 2, True),
            ("third attempt", self.run_record(run_attempt=3), 3, False),
            ("a newer attempt exists", self.run_record(run_attempt=2), 1, False),
            ("run cancelled", self.run_record(conclusion="cancelled"), 1, False),
            ("run still going", self.run_record(status="in_progress", conclusion=None), 1, False),
        ]
        for name, run, attempt, rerun in cases:
            with self.subTest(name):
                names, _ = self.plan(run, jobs, attempt=attempt)
                self.assertEqual(bool(names), rerun)

    def test_an_untagged_run_is_not_rerun_once_main_moved_past_its_source(self):
        jobs = [self.unstarted("Candidate qol-tray (macos)"), self.job(rc.TAG_JOB, "skipped", 0, None)]
        names, reason = self.plan(self.run_record(), jobs, main_unmoved=False)
        self.assertEqual(names, [])
        self.assertIn("main moved", reason)
        tagged = [self.job(rc.TAG_JOB), self.unstarted("Publish qol-tray (macos) to the plugin index / Push to the registry")]
        names, _ = self.plan(self.run_record(), tagged, main_unmoved=False)
        self.assertEqual(len(names), 1)

    @patch.object(rc, "gh_json")
    def test_main_counts_as_unmoved_while_it_holds_only_version_bumps(self, gh_json):
        bump = {"commit": {"message": "chore(plugins): bump plugin versions\n"}}
        change = {"commit": {"message": "fix(qol-tray): something"}}
        cases = [
            ("identical", {"status": "identical", "commits": []}, True),
            ("bump on top", {"status": "ahead", "commits": [bump]}, True),
            ("a change landed", {"status": "ahead", "commits": [bump, change]}, False),
            ("diverged", {"status": "diverged", "commits": [bump]}, False),
        ]
        for name, compare, expected in cases:
            with self.subTest(name):
                gh_json.return_value = compare
                self.assertEqual(rc.main_holds_only_version_bumps_after("qol-tools/qol", "a" * 40), expected)

    @patch.object(rc, "gh_json")
    @patch.object(rc, "exact_ci_run")
    def test_the_command_reruns_the_failed_jobs_of_a_versioning_run(self, exact_run, gh_json):
        repository = {"full_name": "qol-tools/qol"}
        exact_run.return_value = {
            **self.run_record(),
            "id": 77,
            "path": ".github/workflows/plugin-version.yml",
            "event": "workflow_run",
            "head_branch": "main",
            "repository": repository,
            "head_repository": repository,
        }
        macos = {**self.unstarted("Candidate qol-tray (macos)"), "id": 5}
        gh_json.side_effect = [{"jobs": [macos]}, self.NO_RUNNER, {"status": "identical", "commits": []}, {}]
        args = rc.build_parser().parse_args(
            ["rerun-unstarted", "--repo", "qol-tools/qol", "--run-id", "77", "--attempt", "1"]
        )
        with patch("sys.stdout"):
            args.handler(args)
        calls = [call.args[0] for call in gh_json.call_args_list]
        self.assertIn("/repos/qol-tools/qol/actions/runs/77/attempts/1/jobs", calls[0])
        self.assertIn("/repos/qol-tools/qol/check-runs/5/annotations", calls[1])
        self.assertEqual(calls[3], ["--method", "POST", "/repos/qol-tools/qol/actions/runs/77/rerun-failed-jobs"])

    @patch.object(rc, "gh_json")
    @patch.object(rc, "exact_ci_run")
    def test_the_command_refuses_a_run_that_is_not_versioning_on_main(self, exact_run, gh_json):
        exact_run.return_value = {**self.run_record(), "id": 77, "path": ".github/workflows/ci.yml"}
        args = rc.build_parser().parse_args(
            ["rerun-unstarted", "--repo", "qol-tools/qol", "--run-id", "77", "--attempt", "1"]
        )
        with self.assertRaisesRegex(RuntimeError, "not a Versioning run"):
            args.handler(args)
        gh_json.assert_not_called()


class BuildNodeTests(unittest.TestCase):
    def test_build_commands_preserve_release_profile_parity(self):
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
        cases = [
            (
                "plugin",
                "fixture-package",
                "x86_64-unknown-linux-gnu",
                [
                    [
                        "cargo",
                        "build",
                        "--release",
                        "--locked",
                        "-p",
                        "fixture-package",
                        "--target",
                        "x86_64-unknown-linux-gnu",
                    ],
                    verify,
                ],
            ),
            (
                "plugin",
                "qol-voice",
                "x86_64-unknown-linux-gnu",
                [
                    [
                        "cargo",
                        "build",
                        "--release",
                        "--locked",
                        "-p",
                        "qol-voice",
                        "--target",
                        "x86_64-unknown-linux-gnu",
                        "--features",
                        "local-stt",
                        "--features",
                        "sherpa-stt",
                    ],
                    verify,
                ],
            ),
            (
                "qol-tray-linux",
                None,
                None,
                [
                    ["cargo", "deb", "-p", "qol-tray", "--locked", "--target", "x86_64-unknown-linux-gnu"],
                    verify,
                ],
            ),
            (
                "qol-tray-macos",
                None,
                None,
                [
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
                    verify,
                ],
            ),
            (
                "qol-tray-windows",
                None,
                None,
                [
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
                    verify,
                ],
            ),
        ]
        root = SCRIPTS.parents[1]
        for kind, package, target, expected in cases:
            with self.subTest(kind=kind, package=package):
                if kind == "qol-tray-linux":
                    expected.append(
                        [sys.executable, ".github/scripts/linux_compat.py", "--package", "qol-tray", "--target", "x86_64-unknown-linux-gnu"]
                    )
                if kind == "plugin" and target.endswith("-linux-gnu"):
                    expected.append([sys.executable, ".github/scripts/linux_compat.py", "--package", package, "--target", target])
                self.assertEqual(
                    rc.build_commands(root, kind, package, target), expected
                )

    def test_compatibility_failure_cannot_attest_a_successful_build(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            write_tray_workspace(root)
            report = root / "report.json"
            results = [subprocess.CompletedProcess([], code) for code in (0, 0, 1)]
            with patch.object(rc.subprocess, "run", side_effect=results):
                with self.assertRaisesRegex(RuntimeError, "linux_compat.py.*failed"):
                    rc.execute_build(root, "qol-tray-linux", None, None, str(report))
            self.assertEqual(json.loads(report.read_text())["status"], "failed")


class KeptBuildFolderTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        write_tray_workspace(self.root)
        preset = patch.dict("os.environ", {"CARGO_TARGET_DIR": str(self.root / "kept")})
        preset.start()
        self.addCleanup(preset.stop)
        self.built = self.root / "kept" / "x86_64-unknown-linux-gnu"
        self.report = self.root / "report.json"

    def write(self, name: str, content: str):
        path = self.built / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def build_tray(self, packages: list[str], binaries=("qol-tray", "qol-resident-policy")):
        def run(command, **_):
            if command[:2] == ["cargo", "deb"]:
                for name in [*(f"release/{binary}" for binary in binaries), *(f"debian/{name}" for name in packages)]:
                    self.write(name, "new")
            return subprocess.CompletedProcess(command, 0)

        with patch.object(rc.subprocess, "run", side_effect=run):
            rc.execute_build(self.root, "qol-tray-linux", None, None, str(self.report))

    def test_a_package_of_an_earlier_build_never_reaches_the_upload(self):
        self.write("debian/qol-tray_1.0.0_amd64.deb", "old")

        self.build_tray(["qol-tray_2.0.0_amd64.deb"])

        uploaded = {path.name: path.read_text() for path in self.built.glob("debian/*.deb")}
        self.assertEqual(uploaded, {"qol-tray_2.0.0_amd64.deb": "new"})

    def test_the_build_is_refused_unless_it_leaves_exactly_one_package(self):
        for packages in [[], ["qol-tray_2.0.0_amd64.deb", "qol-tray_2.0.0_arm64.deb"]]:
            with self.subTest(packages=packages):
                with self.assertRaisesRegex(RuntimeError, f"left {len(packages)} packages"):
                    self.build_tray(packages)
                self.assertEqual(json.loads(self.report.read_text())["status"], "failed")

    def test_a_binary_of_an_earlier_build_is_gone_before_the_next_one(self):
        self.write("release/qol-tray", "old")
        self.write("release/qol-resident-policy", "old")

        self.build_tray(["qol-tray_2.0.0_amd64.deb"], binaries=())

        self.assertEqual(list(self.built.glob("release/*")), [])


class TargetBuildTests(unittest.TestCase):
    target = "x86_64-unknown-linux-gnu"

    def setUp(self):
        preset = patch.dict("os.environ", {"CARGO_TARGET_DIR": ""})
        preset.start()
        self.addCleanup(preset.stop)
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        write_plugin(self.root, "first", "plugin-first", "1.0.0", ["linux"])
        write_plugin(self.root, "second", "plugin-second", "2.0.0", ["linux"])
        write_plugin(self.root, "third", "plugin-third", "3.0.0", ["linux"])
        self.release = self.root / "target" / self.target / "release"
        self.release.mkdir(parents=True)
        font = self.root / rc.GPUI_FONT_LICENSE
        font.parent.mkdir(parents=True)
        font.write_text("OFL")
        self.tags = rc.parse_release_tags(
            "plugin-first-v1.0.0 plugin-second-v2.0.0 plugin-third-v3.0.0"
        )
        self.reports = self.root / "reports"
        self.dist = self.root / "dist"
        self.output = self.root / "output"
        self.output.write_text("")

    def tearDown(self):
        self.temp.cleanup()

    def build(self, made=("first", "third")):
        def execute_build(root, kind, package, target, report_path):
            if package == "second-package":
                raise RuntimeError("cargo build failed")
            name = package.removesuffix("-package")
            if name in made:
                (self.release / package).write_bytes(name.encode())

        with patch.object(rc, "execute_build", side_effect=execute_build) as build, patch.object(
            rc, "uses_gpui", side_effect=lambda root, package, target: package == "first-package"
        ):
            rc.build_plugins(
                self.root, self.tags, self.target, self.reports, self.dist, str(self.output)
            )
        return build

    def test_each_plugin_builds_alone_and_one_failure_spares_the_rest(self):
        build = self.build()

        self.assertEqual(
            [call.args for call in build.call_args_list],
            [
                (self.root, "plugin", f"{name}-package", self.target, str(self.reports / f"plugin-{name}-v{version}.json"))
                for name, version in [("first", "1.0.0"), ("second", "2.0.0"), ("third", "3.0.0")]
            ],
        )
        self.assertEqual(
            self.output.read_text(),
            f"dist_name_0=dist-plugin-first-v1.0.0-{self.target}\n"
            f"dist_path_0={self.dist / 'plugin-first-v1.0.0'}\n"
            f"dist_name_1=dist-plugin-third-v3.0.0-{self.target}\n"
            f"dist_path_1={self.dist / 'plugin-third-v3.0.0'}\n"
            "failed=plugin-second-v2.0.0\n",
        )
        self.assertEqual(
            sorted(path.name for path in (self.dist / "plugin-first-v1.0.0").iterdir()),
            ["IBM-Plex-OFL.txt", "plugin-first-linux-x86_64"],
        )
        self.assertEqual(
            [path.name for path in (self.dist / "plugin-third-v3.0.0").iterdir()],
            ["plugin-third-linux-x86_64"],
        )
        self.assertEqual(
            (self.dist / "plugin-third-v3.0.0" / "plugin-third-linux-x86_64").read_bytes(),
            b"third",
        )

    def test_a_binary_of_an_earlier_build_is_not_staged_for_one_that_makes_none(self):
        (self.release / "third-package").write_bytes(b"an earlier build")

        self.build(made=("first",))

        self.assertIn("failed=plugin-second-v2.0.0 plugin-third-v3.0.0\n", self.output.read_text())
        self.assertFalse((self.dist / "plugin-third-v3.0.0" / "plugin-third-linux-x86_64").exists())

    def test_more_plugins_than_upload_slots_build_nothing(self):
        with patch.object(rc, "UPLOAD_SLOTS", 2), patch.object(rc, "execute_build") as build:
            with self.assertRaisesRegex(RuntimeError, "3 plugins build for .*, but plugin_candidate has 2 upload slots"):
                rc.build_plugins(
                    self.root, self.tags, self.target, self.reports, self.dist, str(self.output)
                )
        build.assert_not_called()
        self.assertEqual(self.output.read_text(), "")

    def test_font_license_follows_a_gpui_dependency(self):
        cases = [
            ("qol-gpui v0.1.0 (/repo/libs/gpui)\nserde v1.0.0\n", True),
            ("serde v1.0.0\nmy-qol-gpui v1.0.0\n", False),
        ]
        for stdout, expected in cases:
            with self.subTest(expected=expected):
                result = subprocess.CompletedProcess([], 0, stdout=stdout, stderr="")
                with patch.object(rc.subprocess, "run", return_value=result) as run:
                    self.assertEqual(rc.uses_gpui(self.root, "first-package", self.target), expected)
                self.assertEqual(
                    run.call_args.args[0],
                    ["cargo", "tree", "--locked", "-p", "first-package", "--target", self.target, "-e", "normal", "--prefix", "none"],
                )
        failed = subprocess.CompletedProcess([], 101, stdout="", stderr="no such package")
        with patch.object(rc.subprocess, "run", return_value=failed):
            with self.assertRaisesRegex(RuntimeError, "no such package"):
                rc.uses_gpui(self.root, "first-package", self.target)

    def test_font_license_check_reads_the_release_feature_graph(self):
        manifest = self.root / "plugins" / "first" / "plugin.toml"
        manifest.write_text(manifest.read_text() + '\n[build]\nfeatures = ["local-stt", "cuda"]\n')
        result = subprocess.CompletedProcess([], 0, stdout="qol-gpui v0.1.0\n", stderr="")
        with patch.object(rc.subprocess, "run", return_value=result) as run:
            self.assertTrue(rc.uses_gpui(self.root, "first-package", self.target))
        self.assertEqual(
            run.call_args.args[0],
            [
                "cargo", "tree", "--locked", "-p", "first-package", "--target", self.target,
                "--features", "local-stt", "--features", "cuda", "-e", "normal", "--prefix", "none",
            ],
        )


if __name__ == "__main__":
    unittest.main()


class ScriptsImportWithoutTheWorkspaceTests(unittest.TestCase):
    def test_release_candidate_imports_from_a_scripts_only_tree(self):
        import shutil
        import subprocess
        import sys
        import tempfile

        scripts = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as tmp:
            copy = Path(tmp) / "trusted" / ".github" / "scripts"
            shutil.copytree(scripts, copy, ignore=shutil.ignore_patterns("tests", "__pycache__"))
            result = subprocess.run(
                [sys.executable, "-c", "import release_candidate"],
                cwd=copy,
                capture_output=True,
                text=True,
                check=False,
            )
        self.assertEqual(result.returncode, 0, result.stderr)
