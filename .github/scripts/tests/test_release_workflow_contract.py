import os
import re
import subprocess
import sys
import tempfile
import textwrap
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / ".github/scripts"))

import release_candidate as rc
PLATFORMS = ("linux", "macos", "windows")
ATTEST_JOBS = {("release.yml", "attest"), ("qol-tray-host-publish.yml", "attest")}
RELEASE_WORKFLOWS = {"release-lane.yml", "release.yml", "qol-tray-host-publish.yml"}
CARGO_GATE = re.compile(r"\bcargo (?:build|test|clippy|check|nextest run)\b")


def named_step(document, name, indent):
    start = document.index(f"{indent}- name: {name}\n")
    end = document.find(f"\n{indent}- ", start + 1)
    return document[start:end] if end != -1 else document[start:]


def push_source(registry):
    return named_step(registry, "Push registry artifact", "      ")


def workflow_text(name):
    return (ROOT / ".github/workflows" / name).read_text()


def job_section(name, job):
    document = workflow_text(name)
    rest = document.split(f"\n  {job}:\n", 1)[1]
    end = re.search(r"\n(?=  [a-z_][a-z_-]*:\n)", rest)
    return rest[: end.start()] if end else rest


def rendered(line, variable, value):
    def evaluate(expression):
        python = re.sub(rf"{re.escape(variable)} (==|!=) '([^']*)'", lambda m: str((value == m[2]) == (m[1] == "==")), expression[1])
        return eval(python.replace("&&", " and ").replace("||", " or "), {"__builtins__": {}})

    return re.sub(r"\$\{\{ (.*?) \}\}", evaluate, line.strip())


def fake_command(directory, name, body):
    command = Path(directory) / name
    command.write_text(f"#!/usr/bin/env bash\n{body}\n")
    command.chmod(0o755)


def every_job():
    for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
        jobs = path.read_text().split("\njobs:\n", 1)[1]
        for name in re.findall(r"^  ([A-Za-z_][\w-]*):\n", jobs, re.M):
            yield path.name, name, job_section(path.name, name)


def own_machine_jobs():
    return {
        (workflow, job): section
        for workflow, job, section in every_job()
        if re.search(r"^    runs-on: .*vars\.RUNNER", section, re.M)
    }


def machine(section, own_machine, runner, fallback):
    line = next(line for line in section.splitlines() if line.startswith("    runs-on: "))
    expression = line.split("${{ ", 1)[1].removesuffix(" }}")
    python = re.sub(r"needs\.\w+\.outputs\.own_machine", repr(own_machine), expression)
    python = python.replace("!startsWith(vars.RUNNER, 'ubuntu-')", repr(not runner.startswith("ubuntu-")))
    python = python.replace("vars.RUNNER", repr(runner)).replace("inputs.runner", repr(fallback))
    python = python.replace("matrix.os", repr(fallback))
    return evaluated(python)


def evaluated(expression):
    python = expression.replace("&&", "and").replace("||", "or")
    return eval(python, {"__builtins__": {}, "format": lambda pattern, value: pattern.format(value)})


class OwnMachineContractTests(unittest.TestCase):
    def test_every_linux_compile_job_of_a_change_picks_its_machine_the_same_way(self):
        jobs = {key: section for key, section in own_machine_jobs().items() if key not in ATTEST_JOBS}
        self.assertEqual(
            set(jobs),
            {
                ("platform-ci.yml", "check"),
                ("platform-ci.yml", "release-build"),
                ("live-test.yml", "build"),
                ("release-lane.yml", "plugin_candidate"),
                ("release-lane.yml", "qol_tray_linux_candidate"),
            },
        )
        cases = [
            ("true", "own-label", "own-label"),
            ("true", "", "ubuntu-24.04"),
            ("true", "ubuntu-latest", "ubuntu-24.04"),
            ("false", "own-label", "ubuntu-24.04"),
            ("", "own-label", "ubuntu-24.04"),
        ]
        for key, section in jobs.items():
            for own, runner, expected in cases:
                release = key[0] in RELEASE_WORKFLOWS and expected == "own-label"
                wanted = f"{expected}-release" if release else expected
                with self.subTest(job=key, own_machine=own, runner=runner):
                    self.assertEqual(machine(section, own, runner, "ubuntu-24.04"), wanted)

    def test_release_jobs_and_change_jobs_never_share_a_runner_label(self):
        for workflow, job, section in every_job():
            with self.subTest(workflow=workflow, job=job):
                labels = [line for line in section.splitlines() if re.match(r"\s*(runs-on|runner):", line)]
                if workflow not in RELEASE_WORKFLOWS:
                    self.assertNotIn("-release", "\n".join(labels))
                    continue
                for line in labels:
                    rest = line.replace("format('{0}-release', vars.RUNNER)", "")
                    rest = rest.replace("vars.RUNNER != ''", "").replace("startsWith(vars.RUNNER, 'ubuntu-')", "")
                    self.assertNotIn("vars.RUNNER", rest)

    def test_files_are_attested_on_the_kind_of_machine_that_built_them(self):
        self.assertLessEqual(ATTEST_JOBS, set(own_machine_jobs()))
        release = job_section("release.yml", "attest")
        host = job_section("qol-tray-host-publish.yml", "attest")
        cases = [
            ("self-hosted", "own-label", "own-label-release"),
            ("self-hosted", "", "ubuntu-latest"),
            ("self-hosted", "ubuntu-24.04", "ubuntu-latest"),
            ("github-hosted", "own-label", "ubuntu-latest"),
            ("", "own-label", "ubuntu-latest"),
        ]

        def chosen(section, runner, values):
            line = next(line for line in section.splitlines() if line.startswith("    runs-on: "))
            expression = line.split("${{ ", 1)[1].removesuffix(" }}")
            expression = expression.replace(
                "!startsWith(vars.RUNNER, 'ubuntu-')", str(not runner.startswith("ubuntu-"))
            ).replace("vars.RUNNER", repr(runner))
            for variable, value in values.items():
                expression = expression.replace(variable, repr(value))
            return evaluated(expression)

        for built_on, runner, expected in cases:
            with self.subTest(built_on=built_on, runner=runner):
                values = {"matrix.os": "linux", "needs.setup.outputs.linux_machine": built_on}
                self.assertEqual(chosen(release, runner, values), expected)
                self.assertEqual(chosen(host, runner, {"inputs.built_on": built_on}), expected)
        for platform in ["macos", "windows"]:
            with self.subTest(platform=platform):
                values = {"matrix.os": platform, "needs.setup.outputs.linux_machine": "self-hosted"}
                self.assertEqual(chosen(release, "own-label", values), "ubuntu-latest")
        for name, section in [("release.yml", release), ("qol-tray-host-publish.yml", host)]:
            with self.subTest(workflow=name):
                guard = named_step(section, "Require the machine that built the files", "      ")
                self.assertIn("release_candidate.py build-machine", guard)
                self.assertIn("--require", guard)
                self.assertLess(
                    section.index("- name: Require the machine that built the files"),
                    section.index("actions/attest-build-provenance@"),
                )

    def test_the_routing_answer_comes_from_the_script_and_the_variable_is_read_in_place(self):
        for workflow, job in set(own_machine_jobs()) - ATTEST_JOBS:
            section = job_section(workflow, job)
            source = re.search(r"needs\.(\w+)\.outputs\.own_machine", section)[1]
            planner = job_section(workflow, source)
            with self.subTest(workflow=workflow, job=job):
                self.assertIn("own_machine: ${{ steps.machine.outputs.own_machine }}", planner)
                step = named_step(planner, "Choose the machine that compiles", "      ")
                self.assertIn("id: machine", step)
                self.assertRegex(step, r"run: python3 (trusted/)?\.github/scripts/own_machine\.py")
        for workflow, job, section in every_job():
            for line in section.splitlines():
                if "vars.RUNNER" in line:
                    with self.subTest(workflow=workflow, job=job, line=line.strip()):
                        self.assertTrue(line.startswith(("    runs-on: ", "      ON_OWN_MACHINE: ")), line)

    def test_no_job_that_can_run_on_the_own_machine_can_write_or_sign(self):
        for key, section in own_machine_jobs().items():
            with self.subTest(job=key):
                permissions = section.split("    permissions:\n", 1)[1]
                granted = re.match(r"(?:      [a-z-]+: [a-z]+\n)+", permissions)[0].split()
                writes = {name.rstrip(":") for name, level in zip(granted[::2], granted[1::2]) if level != "read"}
                self.assertNotIn("secrets.", section)
                if key in ATTEST_JOBS:
                    self.assertEqual(writes, {"id-token", "attestations"})
                    self.assertNotRegex(section, r"\bcargo\b")
                    self.assertNotIn("rust-setup", section)
                else:
                    self.assertEqual(writes, set())
                    self.assertNotIn("id-token", section)

    def test_a_kept_folder_gives_an_upload_only_what_this_job_built(self):
        for key, section in own_machine_jobs().items():
            with self.subTest(job=key):
                self.assertNotIn("clean:", section)
        picking = [(workflow, job, section) for workflow, job, section in every_job() if "debian/*.deb" in section]
        self.assertEqual(
            {(workflow, job) for workflow, job, _ in picking},
            {("live-test.yml", "build"), ("release-lane.yml", "qol_tray_linux_candidate")},
        )
        for workflow, job, section in picking:
            with self.subTest(workflow=workflow, job=job):
                self.assertIn("--kind qol-tray-linux", section.split("debian/*.deb", 1)[0])
        host = job_section("qol-tray-host-publish.yml", "attest")
        paths = re.findall(r"^\s+(?:subject-)?path: (.+)$", host.split("          path: trusted\n", 1)[1], re.M)
        self.assertEqual(len(paths), 4)
        for path in paths:
            with self.subTest(path=path):
                self.assertTrue(path.startswith("${{ runner.temp }}/"), path)

    def test_every_linux_release_build_shares_one_flag_set_and_target(self):
        flags = "RUSTFLAGS: -D warnings -C link-arg=-fuse-ld=lld"
        platform_jobs = [("platform-ci.yml", job) for job in ["check", "release-build"]]
        for workflow, job in platform_jobs:
            line = next(line for line in job_section(workflow, job).splitlines() if "RUSTFLAGS:" in line)
            with self.subTest(workflow=workflow, job=job):
                self.assertEqual(rendered(line, "inputs.platform", "linux"), flags)
        for workflow, job in [("live-test.yml", "build"), ("release-lane.yml", "qol_tray_linux_candidate")]:
            with self.subTest(workflow=workflow, job=job):
                self.assertIn(f"{flags}\n", job_section(workflow, job))
        for workflow, variable in [("release-lane.yml", "matrix.os"), ("build-cache.yml", "matrix.os")]:
            lines = [line for line in workflow_text(workflow).splitlines() if line.strip().startswith("RUSTFLAGS:")]
            with self.subTest(workflow=workflow):
                self.assertEqual(rendered(lines[0], variable, "ubuntu-24.04"), flags)
        platform_ci = workflow_text("platform-ci.yml")
        builds = re.findall(r"cargo (?:build|check) --release .*", platform_ci)
        self.assertEqual(len(builds), 2)
        for build in builds:
            self.assertIn("$TARGET_ARGS", build)
        self.assertEqual(
            platform_ci.count("inputs.platform == 'linux' && '--target x86_64-unknown-linux-gnu' || ''"),
            len(builds),
        )

    def test_the_cgroup_step_needs_no_root_on_the_own_machine(self):
        step = named_step(job_section("platform-ci.yml", "check"), "Test", "      ")
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        self.assertEqual(len(re.findall(r"\bsudo\b", script)), 1)
        choice = script.split("cgroup_mount=", 1)[0]
        for environment, expected in [("self-hosted", "0"), ("github-hosted", "1"), (None, "1")]:
            with self.subTest(environment=environment):
                env = {key: value for key, value in os.environ.items() if key != "RUNNER_ENVIRONMENT"}
                if environment:
                    env["RUNNER_ENVIRONMENT"] = environment
                result = subprocess.run(
                    ["bash", "-eo", "pipefail", "-c", choice + 'echo "${#elevate[@]}"'],
                    capture_output=True,
                    text=True,
                    env=env,
                )
                self.assertEqual(result.stdout.strip(), expected, result.stderr)


class ReleaseWorkflowContractTests(unittest.TestCase):
    def test_linux_builds_share_a_pinned_baseline_and_isolate_system_library_caches(self):
        import plugin_matrix

        runner = plugin_matrix.RUNNERS["linux"][0][0]
        self.assertEqual(runner, "ubuntu-24.04")
        host = job_section("release-lane.yml", "qol_tray_linux_candidate")
        self.assertIn(f"|| '{runner}' }}}}\n", host)
        for name, contract in [("ci-linux.yml", f"runner: {runner}\n"), ("build-cache.yml", f"- os: {runner}\n")]:
            workflow = workflow_text(name)
            self.assertIn(contract, workflow, name)
            self.assertNotIn("ubuntu-latest", workflow, name)
        setup = (ROOT / ".github/actions/rust-setup/action.yml").read_text()
        self.assertIn("shared-key: ${{ inputs.cache-key }}-${{ env.ImageOS }}", setup)

    def test_setup_reports_whether_the_build_cache_will_be_saved(self):
        action = (ROOT / ".github/actions/rust-setup/action.yml").read_text()
        cache = named_step(action, "Restore or save build cache", "    ")
        self.assertIn("id: build-cache", cache)
        self.assertIn("uses: Swatinem/rust-cache@", cache)
        self.assertIn("save-if: ${{ github.ref == 'refs/heads/main' && inputs.save-cache == 'true' && inputs.lookup-only != 'true' }}", cache)
        outputs = action.split("outputs:\n", 1)[1].split("runs:\n", 1)[0]
        self.assertIn("build-cache-hit:", outputs)
        self.assertIn("value: ${{ steps.build-cache.outputs.cache-hit }}", outputs)

    def test_only_pull_requests_check_the_release_profile(self):
        check = job_section("platform-ci.yml", "check")
        step = named_step(check, "Release profile check", "      ")
        for contract in [
            "if: github.event_name == 'pull_request'",
            "cargo check --release --locked $TARGET_ARGS $BUILD_ARGS",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, step)
        self.assertNotIn("cargo build --release", check)

    def test_checks_restore_the_cache_without_competing_with_the_warmer(self):
        check = job_section("platform-ci.yml", "check")
        setup = check.split("      - uses: ./.github/actions/rust-setup\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("cache-key: ci-${{ inputs.runner }}", setup)
        self.assertIn('save-cache: "false"', setup)

    def test_build_jobs_never_hold_a_cache_deletion_token(self):
        for job in ["check", "release-build", "registry-tool"]:
            with self.subTest(job=job):
                section = job_section("platform-ci.yml", job)
                head = section.split("    steps:", 1)[0]
                self.assertIn("    permissions:\n      contents: read\n", head)
                self.assertNotIn("write", head)
                self.assertNotIn("github.token", section)
                self.assertNotIn("cache_prune.py", section)

    def test_release_build_runs_beside_lint_and_test(self):
        check = job_section("platform-ci.yml", "check")
        self.assertIn(
            "if: ${{ !cancelled() && needs.plan.result == 'success' && needs.plan.outputs.reused != 'true' && "
            "needs.plan.outputs.trusted != 'true' && needs.plan.outputs.skip != 'true' }}",
            check,
        )
        build = job_section("platform-ci.yml", "release-build")
        for contract in [
            "name: release build",
            "needs: [plan, batch]",
            "if: ${{ !cancelled() && needs.plan.result == 'success' && needs.batch.result == 'success' && "
            "needs.batch.outputs.role == 'tail' && needs.batch.outputs.skip != 'true' }}",
            "RUSTFLAGS: -D warnings",
            "cache-key: ci-${{ inputs.runner }}",
            "BUILD_ARGS: ${{ needs.batch.outputs.build }}",
            "cargo build --release --locked $TARGET_ARGS $BUILD_ARGS",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, build)

    def test_main_warms_the_build_cache_outside_the_tests_workflow(self):
        warm = workflow_text("build-cache.yml")
        warm_flags = next(line for line in warm.splitlines() if line.strip().startswith("RUSTFLAGS:"))
        flags = {
            job: next(line for line in job_section("platform-ci.yml", job).splitlines() if line.strip().startswith("RUSTFLAGS:"))
            for job in ["check", "release-build"]
        }
        # The check job, its release check step and the release build share
        # the cache key the warm job saves, so each restates its RUSTFLAGS.
        for platform, runner in [("linux", "ubuntu-24.04"), ("macos", "macos-26-intel"), ("windows", "windows-latest")]:
            expected = rendered(warm_flags, "matrix.os", runner)
            self.assertIn(f"runner: {runner}\n", workflow_text(f"ci-{platform}.yml"))
            for job, line in flags.items():
                with self.subTest(platform=platform, job=job):
                    self.assertEqual(rendered(line, "inputs.platform", platform), expected)
        for contract in [
            "branches: [main]",
            "cancel-in-progress: false",
            "persist-credentials: false",
            "cache-key: ci-${{ matrix.os }}",
            "steps.rust_setup.outputs.build-cache-hit != 'true'",
            "cargo clippy --locked --keep-going $CLIPPY_ARGS -- -D warnings",
            "cargo check --release --locked $TARGET_ARGS $BUILD_ARGS",
            "cargo build --release --locked $TARGET_ARGS $BUILD_ARGS",
            "cargo nextest run --locked $TEST_ARGS --no-run",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, warm)
        self.assertNotIn("actions: write", warm)
        self.assertNotIn("github.token", warm)
        versioning = workflow_text("plugin-version.yml")
        self.assertIn("workflows: [tests, tests linux, tests macos, tests windows]", versioning)
        self.assertNotIn("linker=rust-lld", versioning)

    def test_only_the_queue_tail_plans_a_release_build_against_main(self):
        batch = job_section("platform-ci.yml", "batch")
        for contract in [
            "name: batch",
            "needs: plan",
            "if: github.event_name == 'merge_group'",
            "fetch-depth: 0",
            "run: python3 .github/scripts/queue_batch.py role",
            "if: steps.role.outputs.role == 'tail'",
            "TRUSTED: ${{ needs.plan.outputs.trusted }}",
            "AHEAD_SHA: ${{ github.event.merge_group.base_sha }}",
            'head="$GITHUB_SHA"',
            'if [[ "$TRUSTED" == true ]]; then\n            head="$AHEAD_SHA"\n          fi',
            'BASE_SHA="$(git merge-base origin/main HEAD)" HEAD_SHA="$head" python3 .github/scripts/affected_crates.py',
            "build: ${{ steps.pick.outputs.build }}",
            "skip: ${{ steps.pick.outputs.skip }}",
            'run: python3 .github/scripts/platforms.py pick "$PLATFORM"',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, batch)
        self.assertNotIn("rust-setup", batch)
        self.assertNotIn("write", batch)
        role = job_section("ci.yml", "batch")
        self.assertIn("name: batch role", role)
        self.assertIn("run: python3 .github/scripts/queue_batch.py role", role)
        self.assertNotIn("write", role)

    def test_a_failed_batch_release_build_combines_the_batch(self):
        failure = job_section("ci.yml", "batch-failure").split("\n\n  #", 1)[0]
        for contract in [
            "needs: [batch, platforms]",
            "github.event_name == 'merge_group' && needs.batch.outputs.role == 'tail' && needs.platforms.outputs.release_failed == 'true'",
            "contents: write",
            "pull-requests: write",
            "combined: ${{ steps.combine.outputs.combined }}",
            "run: python3 .github/scripts/queue_batch.py combine",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, failure)
        self.assertNotIn("cargo", failure)

    def test_the_queue_reconciler_runs_from_main_after_every_queue_run(self):
        workflow = (ROOT / ".github/workflows/queue-batch.yml").read_text()
        for contract in [
            "workflow_run:\n    workflows: [tests, tests linux, tests macos, tests windows]\n    types: [completed]",
            "permissions:\n  contents: read",
            "group: ${{ github.event.workflow_run.event == 'merge_group' && 'queue-batch' || "
            "format('queue-batch-{0}', github.run_id) }}\n  cancel-in-progress: false",
            "if: github.event.workflow_run.event == 'merge_group'",
            "actions: write",
            "checks: write",
            "run: python3 .github/scripts/queue_batch.py reconcile",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, workflow)
        self.assertNotIn("ref:", workflow)
        self.assertNotIn("cargo", workflow)

    def test_the_queue_eject_sweep_runs_from_main_after_every_queue_run(self):
        workflow = (ROOT / ".github/workflows/queue-eject.yml").read_text()
        for contract in [
            "workflow_run:\n    workflows: [tests]\n    types: [completed]",
            "permissions:\n  contents: read",
            "group: ${{ github.event.workflow_run.event == 'merge_group' && 'queue-eject' || "
            "format('queue-eject-{0}', github.run_id) }}\n  cancel-in-progress: false",
            "if: github.event.workflow_run.event == 'merge_group'",
            "contents: write",
            "pull-requests: write",
            "run: python3 .github/scripts/queue_eject.py",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, workflow)
        self.assertNotIn("ref:", workflow)
        report = (ROOT / ".github/workflows/ci.yml").read_text().split("  queue-report:\n", 1)[1]
        self.assertIn("contents: write", report.split("    steps:", 1)[0])

    def test_a_failed_versioning_run_reruns_only_jobs_github_never_started(self):
        workflow = (ROOT / ".github/workflows/release-rerun.yml").read_text()
        for contract in [
            "workflow_run:\n    workflows: [Versioning, release lane]\n    types: [completed]\n    branches: [main]",
            "permissions:\n  contents: read",
            "if: github.event.workflow_run.conclusion == 'failure'",
            "actions: write",
            "RUN_ID: ${{ github.event.workflow_run.id }}",
            "RUN_ATTEMPT: ${{ github.event.workflow_run.run_attempt }}",
            "python .github/scripts/release_candidate.py rerun-unstarted",
            "            .github/scripts\n            libs/conventions/src\n",
            "persist-credentials: false",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, workflow)
        self.assertNotIn("ref:", workflow)
        self.assertNotIn("cargo", workflow)
        self.assertNotIn("${{ github.event.workflow_run", workflow.split("    steps:", 1)[1].split("        run: |", 1)[1])
        versioning = (ROOT / ".github/workflows/plugin-version.yml").read_text()
        self.assertIn("name: Versioning\n", versioning)
        self.assertIn(f"    name: {rc.DISPATCH_JOB}\n", versioning)
        lane = workflow_text("release-lane.yml")
        self.assertTrue(lane.startswith("name: release lane\n"))
        self.assertIn(f"    name: {rc.ATTEST_JOB}\n", lane)

    def test_an_intel_mac_gets_the_openssl_it_links_into_apple_silicon_files(self):
        action = (ROOT / ".github/actions/rust-setup/action.yml").read_text()
        step = action.split("    - name: Fetch the Apple Silicon OpenSSL", 1)[1].split("\n    - name: ", 1)[0]

        self.assertIn("runner.arch == 'X64' && contains(inputs.targets, 'aarch64-apple-darwin')", step)
        self.assertIn("AARCH64_APPLE_DARWIN_OPENSSL_DIR=", step)
        for name in ("live-test.yml", "release-lane.yml"):
            workflow = (ROOT / ".github/workflows" / name).read_text()
            self.assertIn("uses: ./.github/actions/rust-setup", workflow)
            self.assertNotIn("rustup target add", workflow)

    def test_every_macos_job_runs_on_the_pool_that_starts_its_jobs(self):
        import plugin_matrix

        labels = {("plugin_matrix.py", row[0]) for row in plugin_matrix.RUNNERS["macos"]}
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            found = re.findall(r"^\s*(?:- )?(?:os|runs-on|runner): *(macos-\S+)", path.read_text(), re.MULTILINE)
            labels.update((path.name, label) for label in found)
        self.assertEqual({label for _, label in labels}, {"macos-26-intel"}, sorted(labels))
        self.assertLessEqual(
            {"ci-macos.yml", "live-test-macos.yml", "release-lane.yml"}, {name for name, _ in labels}
        )

    def test_a_pull_request_run_reruns_only_jobs_github_never_started(self):
        workflow = (ROOT / ".github/workflows/pull-rerun.yml").read_text()
        for contract in [
            "workflow_run:\n    workflows: [tests, tests linux, tests macos, tests windows, live test, live test macos]\n"
            "    types: [completed]\n",
            "permissions:\n  contents: read",
            "github.event.workflow_run.event == 'pull_request' && "
            "(github.event.workflow_run.conclusion == 'failure' || github.event.workflow_run.conclusion == 'cancelled')",
            "actions: write",
            "RUN_ID: ${{ github.event.workflow_run.id }}",
            "RUN_ATTEMPT: ${{ github.event.workflow_run.run_attempt }}",
            "run: python3 .github/scripts/pull_rerun.py",
            "persist-credentials: false",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, workflow)
        self.assertNotIn("ref:", workflow)
        self.assertNotIn("cargo", workflow)

    def test_one_gate_job_carries_the_merge_verdict(self):
        gate = job_section("ci.yml", "gate")
        for contract in [
            "name: ${{ github.event_name == 'merge_group' && 'queue gate' || 'merge gate' }}",
            "needs: [checks, qac, batch, platforms, batch-failure, queue-report]",
            "checks: write",
            "VERDICT: ${{ steps.verdict.outcome }}",
            "run: python3 .github/scripts/queue_batch.py gate",
            "if: ${{ always() && github.event_name != 'push' }}",
            "CHECKS: ${{ needs.checks.result }}",
            "QAC: ${{ needs.qac.result }}",
            "PLATFORMS: ${{ needs.platforms.result }}",
            "VERDICT: ${{ needs.platforms.outputs.verdict }}",
            "ROLE: ${{ needs.platforms.outputs.built == 'true' && 'tail' || 'ahead' }}",
            '*" failure "*|*" cancelled "*) exit 1 ;;',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, gate)
        report = job_section("ci.yml", "queue-report")
        self.assertIn("needs: [checks, qac, batch, platforms, batch-failure]", report)
        self.assertIn("contains(needs.*.result, 'failure') && needs.batch-failure.outputs.combined == ''", report)
        for name in ["ci-linux.yml", "ci-macos.yml", "ci-windows.yml", "platform-ci.yml"]:
            with self.subTest(workflow=name):
                self.assertNotIn("merge gate\n", workflow_text(name))
                self.assertNotIn("checks: write", workflow_text(name))

    def test_repository_lint_is_a_gate_of_its_own_that_no_compile_job_waits_for(self):
        workflow = workflow_text("ci.yml")
        self.assertNotIn("repository-lint", workflow)
        lint = job_section("ci.yml", "qac")
        for contract in [
            "name: qac lint",
            "fetch-depth: 0",
            "runs-on: ubuntu-24.04",
            "if: github.event_name == 'pull_request' || github.event_name == 'merge_group'",
            "BASE_SHA: ${{ github.event.merge_group.base_sha }}",
            'base="${BASE_SHA:-$(git rev-parse HEAD^1)}"',
            'git worktree add --quiet --detach "$RUNNER_TEMP/qol-monorepo" HEAD',
            'lint "--cwd=$RUNNER_TEMP/qol-monorepo" "--base=$base"',
            "process.exit(r.findings.length ? 1 : 0);",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, lint)
        self.assertNotIn("needs:", lint)
        self.assertNotIn("cargo", lint)
        for name in ["ci-linux.yml", "ci-macos.yml", "ci-windows.yml", "platform-ci.yml"]:
            with self.subTest(workflow=name):
                self.assertNotIn("qac", workflow_text(name))
        for job in ["plan", "check", "release-build", "registry-tool"]:
            with self.subTest(job=job):
                head = job_section("platform-ci.yml", job).split("    steps:", 1)[0]
                needs = re.findall(r"^    needs: (.*)$", head, re.MULTILINE)
                self.assertLessEqual(set(re.findall(r"[a-z-]+", " ".join(needs))), {"plan", "batch"})

    def gate_passes(self, event, **changes):
        step = named_step(job_section("ci.yml", "gate"), "Every job passed or was skipped", "      ")
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        results = {"CHECKS": "success", "QAC": "success", "PLATFORMS": "success", "VERDICT": "success", "BATCH": "success"}
        results.update(changes)
        env = {**os.environ, "GITHUB_EVENT_NAME": event, "RESULTS": "success success skipped", **results}
        return subprocess.run(["bash", "-e", "-c", script], capture_output=True, text=True, env=env).returncode == 0

    def test_the_merge_gate_needs_every_compile_free_check_and_the_platform_verdict(self):
        for event in ["pull_request", "merge_group"]:
            self.assertTrue(self.gate_passes(event))
            for name in ["CHECKS", "QAC", "PLATFORMS", "VERDICT"]:
                for result in ["failure", "cancelled", "skipped", ""]:
                    with self.subTest(event=event, name=name, result=result):
                        self.assertFalse(self.gate_passes(event, **{name: result}))
            for result in ["failure", "cancelled"]:
                with self.subTest(event=event, other=result):
                    self.assertFalse(self.gate_passes(event, RESULTS=f"success {result}"))

    def test_the_platform_verdict_reads_the_queued_pull_request(self):
        verdict = job_section("ci.yml", "platforms")
        self.assertIn("HEAD_REF: ${{ github.event.merge_group.head_ref }}", verdict)
        self.assertIn("      pull-requests: read\n", verdict)
        self.assertNotIn(": write", verdict)

    def test_only_the_queue_gate_needs_the_batch_role(self):
        for result in ["failure", "cancelled", "skipped", ""]:
            with self.subTest(batch=result):
                self.assertFalse(self.gate_passes("merge_group", BATCH=result))
                self.assertTrue(self.gate_passes("pull_request", BATCH=result))

    def test_pull_request_runs_record_what_they_tested(self):
        plan = job_section("platform-ci.yml", "plan")
        affected = named_step(plan, "Compute affected crates", "      ")
        for contract in [
            "if: github.event_name != 'merge_group'",
            "QOL_AFFECTED_OUTPUT: ${{ runner.temp }}/affected.json",
            "BASE_SHA: ${{ steps.verdict.outputs.base }}",
            'if [ "$GITHUB_EVENT_NAME" = pull_request ]; then',
            'BASE_SHA="$(git rev-parse --verify --quiet HEAD^1 || true)"',
            "python3 .github/scripts/affected_crates.py",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, affected)
        self.assertNotIn("pull_request.base.sha", plan)
        self.assertNotIn("github.event.before", plan)
        verdict = named_step(plan, "Reuse a verdict this workflow already reached", "      ")
        self.assertIn("PLATFORM: ${{ inputs.platform }}", verdict)
        self.assertLess(plan.index("id: verdict"), plan.index("- name: Compute affected crates"))
        record = named_step(plan, "Record what this run tests", "      ")
        for contract in [
            "if: github.event_name == 'pull_request'",
            "PR_HEAD_SHA: ${{ github.event.pull_request.head.sha }}",
            'python3 .github/scripts/queue_trust.py record "$PR_HEAD_SHA" "$(git rev-parse HEAD^1)"',
            '"$RUNNER_TEMP/affected.json" "$RUNNER_TEMP/tested-base/tested-base.json"',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, record)
        upload = named_step(plan, "Upload the tested base", "      ")
        for contract in [
            "if: github.event_name == 'pull_request'",
            "uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2",
            "name: tested-base",
            "path: ${{ runner.temp }}/tested-base/tested-base.json",
            "retention-days: 7",
            "overwrite: true",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, upload)
        self.assertEqual(plan.count("queue_trust.py"), 2)
        self.assertIn("actions: read", plan.split("    steps:", 1)[0])

    def test_the_queue_plans_from_the_pull_request_run_it_trusts(self):
        plan = job_section("platform-ci.yml", "plan")
        outputs = plan.split("    outputs:\n", 1)[1].split("    steps:\n", 1)[0]
        self.assertIn("trusted: ${{ steps.trust.outputs.trusted }}", outputs)
        for name in ["clippy", "build", "test", "doctest", "skip", "tray_dev", "registry_tool_skip"]:
            with self.subTest(output=name):
                self.assertIn(f"{name}: ${{{{ steps.pick.outputs.{name} }}}}", outputs)
        trust = named_step(plan, "Trust the pull request run", "      ")
        for contract in [
            "id: trust",
            "if: github.event_name == 'merge_group'",
            "GH_TOKEN: ${{ github.token }}",
            "HEAD_REF: ${{ github.event.merge_group.head_ref }}",
            "BASE_SHA: ${{ github.event.merge_group.base_sha }}",
            "HEAD_SHA: ${{ github.sha }}",
            "PLATFORM: ${{ inputs.platform }}",
            'run: python3 .github/scripts/queue_trust.py "$PLATFORM"',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, trust)
        covered = named_step(plan, "Pull request results cover this entry", "      ")
        self.assertIn("if: steps.trust.outputs.trusted == 'true'", covered)
        work = named_step(plan, "This platform has work", "      ")
        self.assertIn("steps.pick.outputs.has_work == 'true'", work)
        for job in ["check", "registry-tool"]:
            with self.subTest(job=job):
                condition = job_section("platform-ci.yml", job).split("    runs-on:", 1)[0]
                self.assertIn("needs.plan.outputs.reused != 'true' && needs.plan.outputs.trusted != 'true'", condition)

    def test_pull_request_runs_test_what_the_queue_trusts(self):
        check = job_section("platform-ci.yml", "check")
        test_steps = re.findall(r"      - name: Test\n(.*?)(?=\n      - name:|\Z)", check, re.S)
        self.assertEqual(len(test_steps), 2)
        for step in [*test_steps, named_step(check, "Install cargo-nextest", "      ")]:
            with self.subTest(step=step.splitlines()[0]):
                self.assertNotIn("pull_request", step)
        self.assertIn("if: runner.os == 'Linux'\n", check)
        self.assertIn("if: runner.os != 'Linux'\n", check)

    def test_no_run_waits_for_the_review_or_watches_for_failures(self):
        scripts = {path.name for path in (ROOT / ".github/scripts").glob("*.py")}
        for name in ["wait_for_review.py", "stop_on_failure.py"]:
            with self.subTest(script=name):
                self.assertNotIn(name, scripts)
        for name, first in [
            ("ci.yml", "  checks:\n"),
            ("platform-ci.yml", "  plan:\n"),
            ("codeql.yml", "  analyze:\n"),
            ("claude-review.yml", "  review:\n"),
        ]:
            with self.subTest(workflow=name):
                workflow = (ROOT / ".github/workflows" / name).read_text()
                for loose in ["Wait for the review", "wait_for_review", "stop_on_failure", "rerun-waits", "\n  follow:\n"]:
                    self.assertNotIn(loose, workflow)
                self.assertNotIn("needs:", workflow.split(first, 1)[1].split("    runs-on:", 1)[0])
        codeql = (ROOT / ".github/workflows/codeql.yml").read_text()
        self.assertIn("group: codeql-${{ github.event_name }}-${{ github.ref }}", codeql)
        self.assertIn("cancel-in-progress: true", codeql)

    def test_no_platform_shares_a_run_with_another_and_a_queue_failure_is_still_reported(self):
        for name in ["ci-linux.yml", "ci-macos.yml", "ci-windows.yml"]:
            with self.subTest(workflow=name):
                workflow = workflow_text(name)
                platform = name.removeprefix("ci-").removesuffix(".yml")
                self.assertEqual(workflow.split("\njobs:\n", 1)[1].count("uses: ./.github/workflows/platform-ci.yml"), 1)
                self.assertIn(f"platform: {platform}\n", workflow)
                self.assertNotIn("needs:", workflow)
        platform_ci = workflow_text("platform-ci.yml")
        for shared in ["strategy:", "matrix.", "fail-fast:"]:
            with self.subTest(shared=shared):
                self.assertNotIn(shared, platform_ci)
        self.assertIsNone(CARGO_GATE.search(workflow_text("ci.yml")))
        self.assertNotIn("actions: write", job_section("ci.yml", "gate"))
        for job in ["gate", "queue-report", "batch-failure"]:
            with self.subTest(job=job):
                condition = job_section("ci.yml", job).split("    runs-on:", 1)[0]
                self.assertIn("if: ${{ always() && ", condition)
        self.assertIn("contains(needs.*.result, 'failure')", job_section("ci.yml", "queue-report"))

    def test_only_a_queue_run_cancels_superseded_runs_and_compiles_nothing(self):
        for name in ["ci.yml", "platform-ci.yml"]:
            with self.subTest(workflow=name):
                supersede = job_section(name, "supersede").split("\n\n  #", 1)[0]
                self.assertIn("if: github.event_name == 'merge_group'", supersede)
                self.assertIn("run: python3 .github/scripts/cancel_superseded_queue_runs.py", supersede)
                self.assertNotIn("rust-setup", supersede)
                self.assertNotIn("cargo", supersede)

    def test_only_a_pass_verdict_or_an_owner_override_satisfies_the_review_check(self):
        workflow = (ROOT / ".github/workflows/claude-review.yml").read_text()
        self.assertIn("  merge_group:\n", workflow.split("jobs:\n", 1)[0])
        verdict = workflow.split("  verdict:\n", 1)[1]
        for contract in [
            "name: claude review",
            "needs: [review, publish]",
            "if: ${{ always() && (github.event_name == 'pull_request' || github.event_name == 'merge_group') }}",
            "run: python3 -P .github/scripts/review_gate.py verdict",
            "VERDICT: ${{ needs.review.outputs.verdict }}",
            "BASE: ${{ github.event.pull_request.base.ref }}",
            "github.event.pull_request.user.login == 'dependabot[bot]'",
            "github.event.pull_request.head.repo.full_name == github.repository",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, verdict)
        self.assertIn("verdict: ${{ steps.verdict.outputs.verdict }}", workflow)
        superseded = named_step(verdict, "End a run a newer review replaced", "      ")
        self.assertIn("if: github.event_name == 'pull_request' && needs.review.result == 'cancelled'", superseded)
        self.assertIn("run: python3 -P .github/scripts/review_gate.py superseded", superseded)
        publish = workflow.split("  publish:\n", 1)[1].split("    runs-on:", 1)[0]
        self.assertIn("needs.review.result != 'cancelled'", publish)

    def test_only_the_owner_overrides_the_review_and_only_for_the_commit_named(self):
        workflow = (ROOT / ".github/workflows/review-override.yml").read_text()
        self.assertIn("  issue_comment:\n    types: [created]\n", workflow.split("jobs:\n", 1)[0])
        self.assertIn("\nrun-name: review override for comment ${{ github.event.comment.id }}\n", workflow.split("jobs:\n", 1)[0])
        override = workflow.split("jobs:\n", 1)[1]
        for contract in [
            "github.event.issue.pull_request &&",
            "startsWith(github.event.comment.body, '/review-override ')",
            "github.event.comment.user.login == 'KMRH47'",
            "github.triggering_actor == 'KMRH47'",
            "COMMENT: ${{ github.event.comment.body }}",
            "run: python3 -P .github/scripts/review_gate.py override",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, override)
        for loose in ["head.sha", "ref:", "name: claude review", "cargo"]:
            with self.subTest(loose=loose):
                self.assertNotIn(loose, override)

    def test_a_pull_request_retargeted_to_main_is_held_until_a_review_against_main(self):
        workflow = (ROOT / ".github/workflows/auto-merge-ready.yml").read_text()
        self.assertIn("    types: [opened, reopened, ready_for_review, edited]\n", workflow.split("jobs:\n", 1)[0])
        arm = workflow.split("  arm:\n", 1)[1]
        self.assertIn("(github.event.action != 'edited' || github.event.changes.base != null)", arm)
        self.assertIn("    permissions:\n      checks: write\n", arm)
        hold = named_step(arm, "Hold the review of the old base", "      ")
        self.assertIn("if: github.event.action == 'edited'", hold)
        self.assertLess(arm.index("- name: Hold the review of the old base"), arm.index("- name: Enable auto-merge"))
        for loose in ["AUTO_MERGE_TOKEN", "gh pr close", "gh run rerun", "in_progress"]:
            with self.subTest(loose=loose):
                self.assertNotIn(loose, hold)
        script = textwrap.dedent(hold.split("        run: |\n", 1)[1])
        with tempfile.TemporaryDirectory() as temp:
            log = Path(temp) / "gh.log"
            gh = Path(temp) / "gh"
            gh.write_text(f'#!/usr/bin/env bash\nprintf "%s\\n" "$GH_TOKEN" "$@" > "{log}"\n')
            gh.chmod(0o755)
            result = subprocess.run(
                ["bash", "-e", "-c", script],
                capture_output=True,
                text=True,
                env={
                    **os.environ,
                    "PATH": f"{temp}:{os.environ['PATH']}",
                    "GH_TOKEN": "workflow",
                    "REPO": "qol-tools/qol",
                    "HEAD_SHA": "0123456789abcdef0123456789abcdef01234567",
                    "OLD_BASE": "fix/stacked-base",
                    "BASE": "main",
                    "RUN_URL": "https://github.com/qol-tools/qol/actions/runs/7",
                },
            )
            reason = (
                "0123456 was reviewed against fix/stacked-base, and the base is now main. "
                "Close and reopen the pull request, or push a commit, to review it against main."
            )
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn(f"::error::{reason}", result.stdout)
            self.assertEqual(
                log.read_text().splitlines(),
                [
                    "workflow",
                    "api",
                    "repos/qol-tools/qol/check-runs",
                    "-f",
                    "name=claude review",
                    "-f",
                    "head_sha=0123456789abcdef0123456789abcdef01234567",
                    "-f",
                    "status=completed",
                    "-f",
                    "conclusion=failure",
                    "-f",
                    "details_url=https://github.com/qol-tools/qol/actions/runs/7",
                    "-f",
                    "output[title]=Review against main",
                    "-f",
                    f"output[summary]={reason}",
                ],
            )

    def test_the_review_reads_the_live_conversation(self):
        workflow = (ROOT / ".github/workflows/claude-review.yml").read_text()
        conversation = named_step(workflow, "Read the conversation", "      ")
        self.assertIn('node "$NODE" conversation --repo "$GITHUB_REPOSITORY" --pr "$PR_NUMBER" --owner KMRH47 --out "$OUT"', conversation)
        review = named_step(workflow, "Review", "      ")
        self.assertIn('--conversation "$OUT/conversation.md"', review)
        self.assertNotIn("github.event.pull_request.body", workflow)

    def test_only_a_failed_review_whose_stream_ended_on_a_usage_error_is_quota(self):
        workflow = (ROOT / ".github/workflows/claude-review.yml").read_text()
        review = named_step(workflow, "Review", "      ")
        self.assertIn(
            'if [ "$status" -ne 0 ] && [ ! -f "$OUT/review/report.json" ] &&\n'
            '             python3 -P .github/scripts/review_gate.py usage "$OUT/stream.jsonl"; then\n'
            '            echo "quota=true" >> "$GITHUB_OUTPUT"',
            review,
        )

    def test_a_follow_up_review_stands_only_on_a_review_of_the_same_base(self):
        workflow = (ROOT / ".github/workflows/claude-review.yml").read_text()
        last = named_step(workflow, "Find the last review", "      ")
        self.assertIn("BASE: ${{ github.event.pull_request.base.ref }}", last)
        script = textwrap.dedent(last.split("        run: |\n", 1)[1])
        sha = "0123456789abcdef0123456789abcdef01234567"
        review = f"<!-- qol-code-review -->\n\n<!-- reviewed {sha} -->\n> [!NOTE]\n> **pass**\n"
        whole = "so this review covers the whole pull request against main."
        for case, previous, notice in [
            ("the same base", f"{review}\n<!-- base main -->\n", None),
            ("another base", f"{review}\n<!-- base fix/stacked-base -->\n", f"0123456 was reviewed against fix/stacked-base, {whole}"),
            ("no recorded base", review, f"0123456 was reviewed against a base it did not record, {whole}"),
            ("no review", "", None),
        ]:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as temp:
                tools, out, output, fetched = Path(temp) / "bin", Path(temp) / "out", Path(temp) / "output", Path(temp) / "git.log"
                tools.mkdir()
                for name, body in [
                    ("gh", 'printf "%s\\n" "{\\"body\\": \\"\\"}"'),
                    ("node", 'cat > /dev/null\n[ -n "$PREVIOUS" ] || exit 0\nmkdir -p "$4"\nprintf "%s" "$PREVIOUS" > "$4/previous.md"\necho "$REVIEWED"'),
                    ("git", f'printf "%s\\n" "$@" > "{fetched}"'),
                ]:
                    (tools / name).write_text(f"#!/usr/bin/env bash\n{body}\n")
                    (tools / name).chmod(0o755)
                result = subprocess.run(
                    ["bash", "-c", script],
                    capture_output=True,
                    text=True,
                    env={
                        **os.environ,
                        "PATH": f"{tools}:{os.environ['PATH']}",
                        "GH_TOKEN": "workflow",
                        "NODE": "/seed/ci-pr.cjs",
                        "OUT": str(out),
                        "PR_NUMBER": "7",
                        "BASE": "main",
                        "GITHUB_REPOSITORY": "qol-tools/qol",
                        "GITHUB_OUTPUT": str(output),
                        "PREVIOUS": previous,
                        "REVIEWED": sha if previous else "",
                    },
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                follow = case == "the same base"
                self.assertEqual(output.read_text() if output.exists() else "", f"sha={sha}\n" if follow else "")
                self.assertEqual(fetched.read_text() if fetched.exists() else "", f"fetch\n-q\n--no-tags\n--depth=1\norigin\n{sha}\n" if follow else "")
                self.assertEqual([line for line in result.stdout.splitlines() if line.startswith("::")], [f"::notice::{notice}"] if notice else [])

    def test_the_review_comment_records_the_base_it_judged(self):
        workflow = (ROOT / ".github/workflows/claude-review.yml").read_text()
        post = named_step(workflow, "Post review comment", "      ")
        self.assertIn("BASE: ${{ github.event.pull_request.base.ref }}", post)
        script = textwrap.dedent(post.split("        run: |\n", 1)[1])
        rendered = "<!-- qol-code-review -->\n\n<!-- reviewed 0123456789abcdef0123456789abcdef01234567 -->\n> [!NOTE]\n> **pass**\n"
        for case, comment in [("a rendered review", rendered), ("no rendered review", "")]:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as temp:
                tools, out, posted = Path(temp) / "bin", Path(temp) / "out", Path(temp) / "posted.md"
                tools.mkdir()
                for name, body in [
                    ("node", 'case "$2" in\n  comment) [ -n "$COMMENT" ] || exit 1; printf "%s" "$COMMENT" > "$4/comment.md" ;;\n  marker) echo "<!-- qol-code-review -->" ;;\nesac'),
                    ("gh", f'for arg in "$@"; do\n  case "$arg" in body=@*) [ -f "${{arg#body=@}}" ] || exit 1; cp "${{arg#body=@}}" "{posted}" ;; esac\ndone'),
                ]:
                    (tools / name).write_text(f"#!/usr/bin/env bash\n{body}\n")
                    (tools / name).chmod(0o755)
                result = subprocess.run(
                    ["bash", "-c", script],
                    capture_output=True,
                    text=True,
                    env={
                        **os.environ,
                        "PATH": f"{tools}:{os.environ['PATH']}",
                        "GH_TOKEN": "workflow",
                        "NODE": "/seed/ci-pr.cjs",
                        "OUT": str(out),
                        "PR_NUMBER": "7",
                        "HEAD_SHA": "0123456789abcdef0123456789abcdef01234567",
                        "BASE": "fix/stacked-base",
                        "RUN_URL": "https://github.com/qol-tools/qol/actions/runs/7",
                        "REPO_URL": "https://github.com/qol-tools/qol",
                        "SECRET_OAUTH": "",
                        "SECRET_PAT": "",
                        "GITHUB_REPOSITORY": "qol-tools/qol",
                        "COMMENT": comment,
                    },
                )
                if comment:
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertEqual(posted.read_text(), f"{rendered}\n<!-- base fix/stacked-base -->\n")
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse((out / "comment.md").exists())
                    self.assertFalse(posted.exists())

    def test_no_workflow_wraps_the_compiler(self):
        sources = [ROOT / ".github/actions/rust-setup/action.yml"]
        sources.extend((ROOT / ".github/workflows").glob("*.yml"))
        for path in sources:
            with self.subTest(path=path.name):
                self.assertNotIn("RUSTC_WRAPPER", path.read_text())

    def test_versioning_waits_for_main_ci(self):
        workflow = (ROOT / ".github/workflows/plugin-version.yml").read_text()

        self.assertIn("workflow_run:", workflow)
        self.assertIn("conclusion == 'success'", workflow)
        self.assertIn(
            "SOURCE_CI_RUN_ID: ${{ github.event.workflow_run.id }}", workflow
        )
        self.assertIn('args+=(--run-id "${SOURCE_CI_RUN_ID}")', workflow)
        self.assertNotIn("push:\n    branches: [main]", workflow)

    def test_only_green_main_pushes_share_the_versioning_queue(self):
        workflow = (ROOT / ".github/workflows/plugin-version.yml").read_text()
        trigger = workflow.split("  workflow_run:\n", 1)[1].split("permissions:", 1)[0]
        self.assertIn("branches: [main]", trigger)
        group = workflow.split("concurrency:\n", 1)[1].split("jobs:\n", 1)[0]
        prepare = workflow.split("  prepare:\n", 1)[1].split("    runs-on:", 1)[0]
        condition = prepare.split("${{", 1)[1].split("}}", 1)[0].strip()
        self.assertIn(" ".join(condition.split()), " ".join(group.split()))
        self.assertIn("&& 'plugin-version-main'", group)
        self.assertIn("|| format('plugin-version-idle-{0}', github.run_id)", group)
        self.assertIn("cancel-in-progress: false", group)

    def test_versioning_releases_mains_head_when_a_stale_run_cancelled_its_run(self):
        workflow = (ROOT / ".github/workflows/plugin-version.yml").read_text()
        prepare = workflow.split("  prepare:\n", 1)[1].split("\n  dispatch:", 1)[0]

        self.assertIn("      actions: read\n", prepare.split("    steps:", 1)[0])
        self.assertLess(
            prepare.index("release_candidate.py newest-source"),
            prepare.index("release_candidate.py verify-source-ci"),
        )
        verify = named_step(prepare, "Verify successful source CI", "      ")
        self.assertIn("SOURCE_SHA: ${{ steps.source.outputs.sha }}", verify)
        self.assertIn("SOURCE_CI_RUN_ID: ${{ steps.source.outputs.run_id }}", verify)
        for name in ["Verify successful source CI", "Compute release versions"]:
            with self.subTest(step=name):
                step = named_step(prepare, name, "      ")
                self.assertIn("if: steps.source.outputs.superseded != 'true'", step)
        candidate = named_step(prepare, "Commit version candidate", "      ")
        self.assertIn("SOURCE_SHA: ${{ steps.source.outputs.sha }}", candidate)

    def test_candidates_are_attested_before_tags_are_created(self):
        attest = job_section("release-lane.yml", "attest")

        self.assertLess(attest.index("release_candidate.py attest"), attest.index('git tag "${tag}"'))
        self.assertNotIn("git tag", workflow_text("plugin-version.yml"))

    def test_a_tag_another_lane_creates_at_the_same_moment_does_not_fail_this_one(self):
        step = named_step(job_section("release-lane.yml", "attest"), "Create immutable tags", "      ")
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        both = {"a-v1.0.0": "candidate", "b-v1.0.0": "candidate"}
        cases = [
            ("no other lane", "", 0, both, 1),
            ("same commit", "candidate", 0, both, 2),
            ("another commit", "other", 1, {"a-v1.0.0": "other"}, 1),
            ("always refused", "refuse", 1, {}, 5),
        ]
        for label, race, code, expected, pushes in cases:
            with self.subTest(case=label), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                env = {
                    **os.environ,
                    "HOME": tmp,
                    "GIT_CONFIG_GLOBAL": os.devnull,
                    "GIT_CONFIG_NOSYSTEM": "1",
                    **{f"GIT_{role}_{field}": "t@t" for role in ("AUTHOR", "COMMITTER") for field in ("NAME", "EMAIL")},
                }

                def git(*args, cwd=root / "source"):
                    return subprocess.run(["git", *args], cwd=cwd, env=env, check=True, capture_output=True, text=True).stdout.strip()

                git("init", "--quiet", "--bare", "remote.git", cwd=root)
                git("clone", "--quiet", "remote.git", "source", cwd=root)
                shas = {}
                for name in ("other", "candidate"):
                    git("commit", "--quiet", "--allow-empty", "-m", name)
                    shas[name] = git("rev-parse", "HEAD")
                git("push", "--quiet", "origin", "HEAD:refs/heads/main")
                attempts = root / "attempts"
                raced = root / "raced"
                action = {
                    "": "",
                    "refuse": "exit 1",
                }.get(race, f'[ -e "{raced}" ] || {{ : > "{raced}"; env -u GIT_QUARANTINE_PATH git update-ref refs/tags/a-v1.0.0 {shas.get(race)}; }}')
                hook = root / "remote.git/hooks/pre-receive"
                hook.write_text(f'#!/bin/sh\necho push >> "{attempts}"\n{action}\n')
                hook.chmod(0o755)
                tools = root / "tools"
                tools.mkdir()
                fake_command(tools, "sleep", ":")

                result = subprocess.run(
                    ["bash", "-c", script],
                    cwd=root / "source",
                    capture_output=True,
                    text=True,
                    timeout=60,
                    env={
                        **env,
                        "PATH": f"{tools}{os.pathsep}{env['PATH']}",
                        "RELEASE_TAGS": "a-v1.0.0 b-v1.0.0",
                        "CANDIDATE_SHA": shas["candidate"],
                        "APP_TOKEN": "token",
                        "GITHUB_REPOSITORY": "o/r",
                        "GIT_CONFIG_COUNT": "1",
                        "GIT_CONFIG_KEY_0": f"url.{root / 'remote.git'}.insteadOf",
                        "GIT_CONFIG_VALUE_0": "https://x-access-token:token@github.com/o/r.git",
                    },
                )

                listed = git("for-each-ref", "--format=%(refname:short) %(objectname)", "refs/tags", cwd=root / "remote.git")
                self.assertEqual(result.returncode, code, result.stdout + result.stderr)
                self.assertEqual(dict(line.split() for line in listed.splitlines()), {tag: shas[name] for tag, name in expected.items()})
                self.assertEqual(len(attempts.read_text().splitlines()), pushes)

    def test_the_registry_tool_knows_the_font_license_the_lanes_ship(self):
        resolver = (ROOT / "tools/plugin-registry/src/asset_resolver.rs").read_text()

        self.assertIn(f'const FONT_LICENSE_SOURCE: &str = "{rc.GPUI_FONT_LICENSE}";', resolver)
        self.assertIn('const FONT_LICENSE_ASSET: &str = "IBM-Plex-OFL.txt";', resolver)
        self.assertIn('files / "IBM-Plex-OFL.txt"', (ROOT / ".github/scripts/release_candidate.py").read_text())

    def test_candidate_release_set_remains_atomic(self):
        job = job_section("release-lane.yml", "attest")
        condition = job.split("    if: >-\n", 1)[1].split("    runs-on:", 1)[0]
        for candidate in ["plugin_candidate", *(f"qol_tray_{platform}_candidate" for platform in PLATFORMS)]:
            with self.subTest(candidate=candidate):
                self.assertIn(f"needs.{candidate}.result == 'success'", condition)
                self.assertIn(f"needs.{candidate}.result == 'skipped'", condition)
                self.assertNotIn(f"needs.{candidate}.result == 'failure'", condition)
        self.assertIn(
            'git push --atomic "https://x-access-token:${APP_TOKEN}@github.com/${GITHUB_REPOSITORY}.git" "${new_tags[@]}"',
            job,
        )
        attest = named_step(job, "Attest exact release candidate", "      ")
        for contract in [
            '--tags "${RELEASE_TAGS}"',
            '--os "${LANE_OS}"',
            "--root source",
            '--build-reports "${RUNNER_TEMP}/candidate-builds"',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, attest)
        reports = named_step(job, "Download candidate build reports", "      ")
        self.assertIn("pattern: candidate-*", reports)

    def test_the_lane_jobs_that_can_write_run_the_scripts_from_main(self):
        self.assertIn("if: github.ref == 'refs/heads/main'", job_section("release-lane.yml", "check"))
        self.assertIn("github.ref == 'refs/heads/main'", job_section("release-lane.yml", "report"))
        for job in ["check", "source", "attest", "report"]:
            section = job_section("release-lane.yml", job)
            with self.subTest(job=job):
                trusted = named_step(section, "Checkout release scripts from main", "      ")
                for contract in ["ref: main", "path: trusted", "persist-credentials: false"]:
                    self.assertIn(contract, trusted)
                self.assertNotRegex(section, r"python3? (?!trusted/)\S*\.github/scripts")
                self.assertNotRegex(section, r"uses: \./")
                self.assertNotRegex(section, r"\bcargo\b")
        dispatch = job_section("release-lane.yml", "dispatch")
        self.assertNotIn("actions/checkout@", dispatch)
        for job in ["plugin_candidate", *(f"qol_tray_{platform}_candidate" for platform in PLATFORMS)]:
            with self.subTest(job=job):
                permissions = job_section("release-lane.yml", job).split("    permissions:\n", 1)[1]
                granted = re.match(r"(?:      [a-z-]+: [a-z]+\n)+", permissions)[0]
                self.assertEqual(granted, "      contents: read\n")

    def test_releases_publish_the_attested_candidate_files(self):
        self.assertNotIn("probe", workflow_text("release-lane.yml"))
        self.assertFalse((ROOT / ".github/scripts/release_probe.py").exists())
        for platform in PLATFORMS:
            with self.subTest(platform=platform):
                job = job_section("release-lane.yml", f"qol_tray_{platform}_candidate")
                self.assertIn(f"if: inputs.os == '{platform}' && ", job)
                upload = named_step(job, "Upload release files", "      ")
                self.assertIn(f"name: dist-${{{{ needs.check.outputs.qol_tray_tag }}}}-{platform}", upload)
                self.assertIn("retention-days: 90", upload)
        for name in ["release.yml", "qol-tray-release.yml"]:
            with self.subTest(workflow=name):
                release = workflow_text(name)
                self.assertNotRegex(release, r"release_candidate\.py build(-plugins)?(?![\w-])")
                self.assertNotIn("cache-key: plugin-release-", release)
                self.assertNotIn("cache-key: qol-tray-", release)
                self.assertIn("actions: read", release)
                self.assertNotIn("actions: write", release.split("  index:\n", 1)[0])
        self.assertIn("lanes: ${{ steps.verify.outputs.lanes }}", workflow_text("release.yml"))
        attest = job_section("release.yml", "attest")
        self.assertIn("include: ${{ fromJSON(needs.setup.outputs.lanes) }}", attest)
        download = named_step(attest, "Download candidate files", "      ")
        for contract in [
            "run-id: ${{ matrix.run }}",
            "github-token: ${{ github.token }}",
            "pattern: dist-${{ env.RELEASE_TAG }}-*",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, download)
        tray = workflow_text("qol-tray-release.yml")
        release = job_section("qol-tray-release.yml", "release")
        for platform, label in zip(PLATFORMS, ("Linux", "macOS", "Windows")):
            with self.subTest(platform=platform):
                self.assertIn(f"{platform}_run: ${{{{ steps.verify.outputs.{platform}_run }}}}", tray)
                download = named_step(release, f"Download the {label} files", "      ")
                for contract in [
                    f"run-id: ${{{{ needs.gate.outputs.{platform}_run }}}}",
                    "github-token: ${{ github.token }}",
                    f"name: dist-${{{{ env.RELEASE_TAG }}}}-{platform}\n",
                    f"path: artifacts/dist-${{{{ env.RELEASE_TAG }}}}-{platform}",
                ]:
                    self.assertIn(contract, download)

    def test_versioning_builds_every_plugin_of_a_target_in_one_job(self):
        plugin = job_section("release-lane.yml", "plugin_candidate")
        self.assertIn("name: Candidate plugins (${{ matrix.target }})", plugin)
        self.assertIn("matrix: ${{ fromJSON(needs.check.outputs.plugin_matrix) }}", plugin)
        build = named_step(plugin, "Build exact plugin candidates", "      ")
        for contract in [
            "RELEASE_TAGS: ${{ needs.check.outputs.tags }}",
            "release_candidate.py build-plugins",
            '--target "${TARGET}"',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, build)
        self.assertNotIn("matrix.package", plugin)
        self.assertIn("id: candidates", build)
        self.assertNotIn("upload-next-dist", plugin)
        plugins = len(list(ROOT.glob("plugins/*/plugin.toml")))
        self.assertGreaterEqual(
            rc.UPLOAD_SLOTS,
            plugins,
            "raise UPLOAD_SLOTS and add upload slots to plugin_candidate: one target can build every plugin",
        )
        self.assertEqual(plugin.count("      - name: Upload release files "), rc.UPLOAD_SLOTS)
        for slot in range(rc.UPLOAD_SLOTS):
            with self.subTest(slot=slot):
                upload = named_step(plugin, f"Upload release files {slot}", "      ")
                for contract in [
                    f"if: steps.candidates.outputs.dist_name_{slot} != ''",
                    "uses: actions/upload-artifact@",
                    f"name: ${{{{ steps.candidates.outputs.dist_name_{slot} }}}}",
                    f"path: ${{{{ steps.candidates.outputs.dist_path_{slot} }}}}",
                    "retention-days: 90",
                    "if-no-files-found: error",
                ]:
                    self.assertIn(contract, upload)
                self.assertLess(
                    plugin.index(f"- name: Upload release files {slot}\n"),
                    plugin.index("- name: Require every plugin candidate"),
                )
        require = named_step(plugin, "Require every plugin candidate", "      ")
        self.assertIn("if: steps.candidates.outputs.failed != ''", require)
        self.assertIn("FAILED: ${{ steps.candidates.outputs.failed }}", require)
        self.assertIn("exit 1", require)
        reports = named_step(plugin, "Upload build reports", "      ")
        self.assertIn("if: always()", reports)
        self.assertIn("name: candidate-plugins-${{ matrix.target }}", reports)
        self.assertIn("path: ${{ runner.temp }}/release-build-reports", reports)

    def test_release_workflows_verify_exact_candidate(self):
        for name in ["release.yml", "qol-tray-release.yml"]:
            with self.subTest(workflow=name):
                workflow = (ROOT / ".github/workflows" / name).read_text()
                verify = workflow.index("release_candidate.py verify")
                download = workflow.index("actions/download-artifact@")
                self.assertLess(verify, download)

    def test_release_workflows_verify_with_the_scripts_from_main(self):
        for name, gate_end in [("release.yml", "  registry:\n"), ("qol-tray-release.yml", "  release:\n")]:
            with self.subTest(workflow=name):
                workflow = (ROOT / ".github/workflows" / name).read_text()
                gate = workflow.split(gate_end, 1)[0]
                trusted = named_step(gate, "Checkout release scripts from main", "      ")
                for contract in ["ref: main", "path: trusted", "sparse-checkout: |\n            .github/scripts\n            libs/conventions/src", "persist-credentials: false"]:
                    with self.subTest(contract=contract):
                        self.assertIn(contract, trusted)
                self.assertIn("python trusted/.github/scripts/release_candidate.py verify", gate)
                self.assertNotIn("python .github/scripts/release_candidate.py verify", gate)

    def test_versioning_prepare_runs_in_the_main_only_environment(self):
        workflow = (ROOT / ".github/workflows/plugin-version.yml").read_text()
        prepare = workflow.split("  prepare:\n", 1)[1].split("\n  dispatch:", 1)[0]
        self.assertIn("    environment: versioning\n", prepare.split("    steps:", 1)[0])
        mint = named_step(prepare, "Mint the versioning app token", "      ")
        for contract in [
            "uses: actions/create-github-app-token@64ab729a6294000f5aa4a4bc0b73d1f32bc45510",
            "client-id: ${{ vars.VERSIONING_APP_CLIENT_ID }}",
            "private-key: ${{ secrets.VERSIONING_APP_PRIVATE_KEY }}",
            "permission-contents: write",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, mint)
        self.assertEqual([line.strip() for line in mint.splitlines() if "permission-" in line], ["permission-contents: write"])
        checkout = named_step(prepare, "Checkout successful source commit", "      ")
        self.assertIn("token: ${{ steps.app.outputs.token }}", checkout)
        self.assertLess(prepare.index("Mint the versioning app token"), prepare.index("Checkout successful source commit"))
        self.assertNotIn("VERSIONING_DEPLOY_KEY", workflow)
        self.assertNotIn("ssh-key:", workflow)

    def test_release_tags_are_pushed_by_the_versioning_app_and_start_nothing(self):
        lane = workflow_text("release-lane.yml")
        job = job_section("release-lane.yml", "attest")
        head = job.split("    steps:", 1)[0]
        self.assertIn("    environment: versioning\n", head)
        self.assertIn("      contents: read\n", head)
        self.assertNotIn("contents: write", head)
        for name in ["Checkout release scripts from main", "Checkout the candidate"]:
            with self.subTest(checkout=name):
                self.assertIn("persist-credentials: false", named_step(job, name, "      "))
        mint = named_step(job, "Mint the versioning app token", "      ")
        for contract in [
            "uses: actions/create-github-app-token@64ab729a6294000f5aa4a4bc0b73d1f32bc45510",
            "client-id: ${{ vars.VERSIONING_APP_CLIENT_ID }}",
            "private-key: ${{ secrets.VERSIONING_APP_PRIVATE_KEY }}",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, mint)
        self.assertEqual([line.strip() for line in mint.splitlines() if "permission-" in line], ["permission-contents: write"])
        tags = named_step(job, "Create immutable tags", "      ")
        self.assertIn("APP_TOKEN: ${{ steps.app.outputs.token }}", tags)
        self.assertEqual(job.count("steps.app.outputs.token"), 1)
        self.assertEqual(job.count("APP_TOKEN"), 2)
        self.assertNotIn("git remote set-url", job)
        self.assertLess(job.index("Attest exact release candidate"), job.index("Mint the versioning app token"))
        for workflow in [lane, workflow_text("plugin-version.yml")]:
            self.assertEqual(workflow.count("secrets.VERSIONING_APP_PRIVATE_KEY"), 1)
            self.assertEqual(workflow.count("steps.app.outputs.token"), 1)
        for name in ["release-lane.yml", "release.yml", "qol-tray-release.yml"]:
            with self.subTest(workflow=name):
                triggers = workflow_text(name).split("\npermissions:", 1)[0]
                self.assertIn("  workflow_dispatch:\n", triggers)
                self.assertNotRegex(triggers, r"(?m)^  (push|workflow_run|pull_request|schedule):")

    def test_ci_runs_release_profile_builds(self):
        workflow = workflow_text("platform-ci.yml")

        self.assertIn("cargo check --release --locked $TARGET_ARGS $BUILD_ARGS", workflow)
        self.assertIn("cargo build --release --locked $TARGET_ARGS $BUILD_ARGS", workflow)
        self.assertIn("if: github.event_name == 'merge_group'", workflow)
        self.assertIn("RUSTFLAGS: -D warnings", workflow)
        self.assertNotIn("debug-assertions", workflow)
        self.assertIn("timeout-minutes:", workflow)
        for platform in ["linux", "macos", "windows"]:
            with self.subTest(platform=platform):
                self.assertIn("  merge_group:\n", workflow_text(f"ci-{platform}.yml"))

    def test_ci_matches_the_release_pipeline_lockfile_strictness(self):
        lenient = [
            line.strip()
            for name in ["ci.yml", "platform-ci.yml"]
            for line in workflow_text(name).splitlines()
            if CARGO_GATE.search(line)
            and not line.strip().startswith("#")
            and "--locked" not in line
        ]
        self.assertEqual(
            lenient,
            [],
            "every CI cargo gate must pass --locked so a stale Cargo.lock cannot "
            "reach the --locked release pipeline",
        )

    def test_every_workflow_runs_cargo_against_the_lockfile(self):
        command = re.compile(
            r"^\s*(?:run: )?cargo (?:build|check|clippy|metadata|nextest|run|test|tree)\b"
        )
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            with self.subTest(workflow=path.name):
                lenient = [
                    line.strip()
                    for line in path.read_text().splitlines()
                    if command.search(line) and "--locked" not in line
                ]
                self.assertEqual(lenient, [])

    def test_the_dependency_gate_checks_the_lockfile_against_deny_toml(self):
        workflow = (ROOT / ".github/workflows/cargo-deny.yml").read_text()
        config = (ROOT / "deny.toml").read_text()
        codeql = (ROOT / ".github/codeql/codeql-config.yml").read_text()

        self.assertIn("cargo deny --locked check advisories bans sources", workflow)
        self.assertIn("schedule:", workflow)
        self.assertIn("      - Cargo.lock\n", workflow)
        self.assertIn("      - deny.toml\n", workflow)
        self.assertNotIn("cargo build", workflow)
        self.assertIn("[advisories]", config)
        self.assertIn('yanked = "deny"', config)
        self.assertIn('unknown-git = "deny"', config)
        for ignored in tomllib.loads(config)["advisories"]["ignore"]:
            with self.subTest(advisory=ignored):
                self.assertIsInstance(ignored, dict)
                self.assertEqual(sorted(ignored), ["id", "reason"])
                self.assertRegex(ignored["reason"], r"\((?:security review T12|#[0-9]+)\)$")
        self.assertNotIn('"vendor/**"', codeql)
        self.assertIn('"vendor/ravif/**"', codeql)

    def test_queue_jobs_with_write_permissions_run_scripts_from_main(self):
        cases = {
            "ci.yml": {"batch-failure", "gate", "supersede", "queue-report"},
            "platform-ci.yml": {"supersede", "red-report"},
        }
        for name, expected in cases.items():
            jobs = workflow_text(name).split("\njobs:\n", 1)[1]
            checked = set()
            for section in re.split(r"\n(?=  [a-z][a-z-]*:\n)", jobs):
                job = section.strip().split(":", 1)[0]
                if "    permissions:\n" not in section:
                    continue
                permissions = section.split("    permissions:\n", 1)[1].split("\n    steps:", 1)[0]
                if "write" not in permissions:
                    continue
                checked.add(job)
                with self.subTest(workflow=name, job=job):
                    checkout = section.split("actions/checkout@", 1)[1].split("\n\n", 1)[0]
                    for contract in ["ref: main", "sparse-checkout: .github/scripts", "persist-credentials: false"]:
                        self.assertIn(contract, checkout)
            with self.subTest(workflow=name):
                self.assertEqual(checked, expected)

    def test_trusted_script_checkouts_carry_the_files_the_scripts_import(self):
        for name in ("release.yml", "qol-tray-release.yml"):
            workflow = (ROOT / ".github/workflows" / name).read_text()
            with self.subTest(workflow=name):
                trusted = workflow.split("          path: trusted\n", 1)[1]
                sparse = trusted.split("          persist-credentials: false\n", 1)[0]
                self.assertIn("            .github/scripts\n", sparse)
                self.assertIn("            libs/conventions/src\n", sparse)
                self.assertIn("python trusted/.github/scripts/release_candidate.py verify", workflow)

    def test_ci_asserts_lockfile_freshness_with_a_full_resolve(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()

        self.assertIn("cargo metadata --locked --format-version 1", workflow)
        self.assertNotIn(
            "cargo metadata --locked --no-deps",
            workflow,
            "--no-deps skips resolution and exits 0 against a stale lockfile",
        )

    def test_nextest_preserves_affected_scope_and_documentation_on_each_platform(self):
        check_job = job_section("platform-ci.yml", "check")
        test_steps = re.findall(r"      - name: Test\n(.*?)(?=\n      - name:|\Z)", check_job, re.S)
        self.assertEqual(len(test_steps), 2)
        self.assertRegex(check_job, r"tool: cargo-nextest@\d+\.\d+\.\d+")
        for step in test_steps:
            with self.subTest(step=step.splitlines()[0]):
                self.assertIn("TEST_ARGS: ${{ needs.plan.outputs.test }}", step)
                self.assertIn("DOCTEST: ${{ needs.plan.outputs.doctest }}", step)
                self.assertIn('if [ "$DOCTEST" = "true" ]; then', step)
                self.assertIn(
                    "cargo nextest run --locked $TEST_ARGS --no-fail-fast --retries 0 --no-tests=pass --ignore-default-filter",
                    step,
                )
                self.assertIn("cargo test --locked $TEST_ARGS --doc", step)
                self.assertLess(step.index("cargo nextest run"), step.index("cargo test"))

    def test_windows_tests_run_once_in_the_check_leg(self):
        workflow = workflow_text("ci.yml") + workflow_text("platform-ci.yml") + workflow_text("ci-windows.yml")

        for loose in ["process-windows", "windows_process", "windows_dev_build", "ci-windows-sandbox"]:
            with self.subTest(loose=loose):
                self.assertNotIn(loose, workflow)

    def test_workspace_gates_run_on_every_change_and_wait_for_no_compile_job(self):
        checks = job_section("ci.yml", "checks")
        self.assertNotIn("needs:", checks)
        for name in ["Install cargo-hakari", "Workspace-hack is current", "Lockfile is current", "Format"]:
            with self.subTest(step=name):
                step = named_step(checks, name, "      ").split("\n        run:", 1)[0]
                self.assertNotIn("if:", step)
                self.assertNotIn(f"name: {name}\n", workflow_text("platform-ci.yml"))

    def test_the_registry_tool_builds_only_when_the_plan_reaches_it(self):
        job = job_section("platform-ci.yml", "registry-tool").split("    runs-on:", 1)[0]

        self.assertIn("inputs.platform == 'linux'", job)
        self.assertIn("needs.plan.outputs.registry_tool_skip != 'true' }}", job)
        self.assertNotIn("outputs.skip", job)

    def test_windows_lints_and_tests_the_affected_plan_like_the_other_runners(self):
        self.assertIn("runner: windows-latest\n", workflow_text("ci-windows.yml"))
        check = job_section("platform-ci.yml", "check")
        for contract in [
            "CLIPPY_ARGS: ${{ needs.plan.outputs.clippy }}",
            "TEST_ARGS: ${{ needs.plan.outputs.test }}",
            "    defaults:\n      run:\n        shell: bash\n",
            "if: runner.os != 'Linux'\n",
            "cargo clippy --locked --keep-going $CLIPPY_ARGS -- -D warnings",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, check)

    def test_main_warms_the_release_build_cache_on_every_os(self):
        warm = (ROOT / ".github/workflows/build-cache.yml").read_text()
        self.assertNotIn("release_build", warm)
        for contract in [
            "          - os: windows-latest\n            plan: windows\n",
            "          - os: ubuntu-24.04\n            plan: ubuntu\n",
            "          - os: macos-26-intel\n            plan: macos\n",
            "    timeout-minutes: ${{ matrix.os == 'macos-26-intel' && 180 || 90 }}\n",
            "    defaults:\n      run:\n        shell: bash\n",
            "          cargo build --release --locked $TARGET_ARGS $BUILD_ARGS\n",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, warm)

    def test_the_intel_macos_test_job_has_time_to_compile_without_a_build_cache(self):
        self.assertIn(
            "timeout-minutes: ${{ inputs.platform == 'linux' && 45 || inputs.platform == 'macos' && 150 || 75 }}",
            job_section("platform-ci.yml", "check"),
        )

    def test_tray_release_ships_the_windows_executable_and_installer_bundle(self):
        workflow = (ROOT / ".github/workflows/qol-tray-release.yml").read_text()
        job = job_section("release-lane.yml", "qol_tray_windows_candidate")
        for contract in [
            "runs-on: windows-latest",
            "RUSTFLAGS: -D warnings -C link-arg=/Brepro -C target-feature=+crt-static",
            "cache-key: qol-tray-windows",
            "--kind qol-tray-windows",
            'cp "${BUILT}/qol-tray.exe" "dist/${BUNDLE}.exe"',
            'cp "${BUILT}/qol-tray.exe" "${BUILT}/qol-tray-install.exe" "${BUNDLE}/"',
            '7z a -tzip "dist/${BUNDLE}.zip" "${BUNDLE}"',
            "BUNDLE=qol-tray-windows-x86_64",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, job)
        release = workflow.split("  release:\n", 1)[1]
        self.assertIn("needs: gate", release)
        self.assertIn("for platform in linux macos windows; do", named_step(release, "Require every platform", "      "))
        updater = (ROOT / "apps/tray/src/updates/platform/windows/mod.rs").read_text()
        self.assertIn('format!("qol-tray-windows-{}.exe", std::env::consts::ARCH)', updater)

    def test_merge_queue_builds_windows_release_binaries(self):
        build = job_section("platform-ci.yml", "release-build")

        self.assertNotIn("windows_apps", workflow_text("platform-ci.yml"))
        self.assertIn("runner: windows-latest\n", workflow_text("ci-windows.yml"))
        for contract in [
            "BUILD_ARGS: ${{ needs.batch.outputs.build }}",
            "timeout-minutes: ${{ inputs.platform == 'linux' && 45 || 75 }}",
            "    defaults:\n      run:\n        shell: bash\n",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, build)

    def test_windows_builds_link_the_c_runtime_statically(self):
        for name in [
            "platform-ci.yml",
            "live-test.yml",
            "build-cache.yml",
            "release.yml",
            "release-lane.yml",
            "qol-tray-release.yml",
        ]:
            workflow = (ROOT / ".github/workflows" / name).read_text()
            for line in workflow.splitlines():
                if "RUSTFLAGS:" in line and ("windows" in line or "/Brepro" in line):
                    with self.subTest(workflow=name, line=line.strip()):
                        self.assertIn("-C target-feature=+crt-static", line)
                        self.assertIn("-D warnings", line)

    def test_windows_release_jobs_get_a_longer_timeout(self):
        conditional = "timeout-minutes: ${{ matrix.os == 'ubuntu-24.04' && 120 || 180 }}"
        cases = [("plugin_candidate", conditional), ("qol_tray_windows_candidate", "timeout-minutes: 75")]
        for job, timeout in cases:
            with self.subTest(job=job):
                self.assertIn(timeout, job_section("release-lane.yml", job))

    def test_every_linux_install_kind_finds_its_update_file_in_the_index(self):
        prepare = named_step(job_section("release-lane.yml", "qol_tray_linux_candidate"), "Prepare artifacts", "      ")
        self.assertIn('debian/*.deb "dist/qol-tray-linux-${ARCH}.deb"', prepare)
        self.assertIn('BUNDLE="qol-tray-linux-${ARCH}"', prepare)
        published = job_section("release-lane.yml", "qol_tray_publish")
        self.assertIn("'qol-tray-linux-x86_64.tar.gz qol-tray-linux-x86_64.deb qol-linux-x86_64'", published)
        updater = (ROOT / "apps/tray/src/updates/platform/linux/mod.rs").read_text()
        self.assertIn('format!("qol-tray-linux-{}.{extension}", std::env::consts::ARCH)', updater)

    def test_every_platform_ships_the_qol_command_its_tray_installs(self):
        published = job_section("release-lane.yml", "qol_tray_publish")
        cases = [
            ("linux", '"dist/qol-linux-${ARCH}"', "qol-linux-x86_64"),
            ("macos", '"${DIST_DIR}/qol-macos-universal"', "qol-macos-universal"),
            ("windows", "dist/qol-windows-x86_64.exe", "qol-windows-x86_64.exe"),
        ]
        for platform, packed, asset in cases:
            with self.subTest(platform=platform):
                self.assertIn(packed, job_section("release-lane.yml", f"qol_tray_{platform}_candidate"))
                self.assertIn(f" {asset}'", published)
                updater = ROOT / f"apps/tray/src/updates/platform/{platform}/mod.rs"
                self.assertIn(f'CLI_ASSET: &str = "{asset}";', updater.read_text())

    def test_tray_builds_reach_the_index_only_after_the_release_is_tagged(self):
        publish = (ROOT / ".github/workflows/qol-tray-host-publish.yml").read_text()
        job = job_section("release-lane.yml", "qol_tray_publish")
        needs = job.split("    needs:\n", 1)[1].split("    if:", 1)[0]
        self.assertEqual(needs.split(), ["-", "check", "-", "attest"])
        for contract in [
            "needs.attest.result == 'success'",
            "!cancelled() &&",
            "uses: ./.github/workflows/qol-tray-host-publish.yml",
            "os: ${{ inputs.os }}",
            "revision: ${{ inputs.candidate_sha }}",
            "built_on: ${{ needs.attest.outputs.machine }}",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, job)
        attest = publish.split("  attest:\n", 1)[1].split("\n  registry:\n", 1)[0]
        self.assertIn("actions/attest-build-provenance@", attest)
        self.assertIn("retention-days: 90", named_step(attest, "Upload host files", "      "))
        self.assertNotIn("cargo", attest)
        registry = publish.split("  registry:\n", 1)[1].split("\n  index:\n", 1)[0]
        self.assertIn("needs: attest", registry)
        self.assertIn("persist-credentials: false", registry)
        self.assertNotIn("id-token", registry)
        build = named_step(registry, "Build registry tool", "      ")
        self.assertNotIn("token", build)
        index = publish.split("  index:\n", 1)[1]
        self.assertIn("needs: registry", index)
        self.assertIn("gh workflow run plugin-index.yml --ref main", index)

    def test_tray_release_builds_drop_checkout_credentials(self):
        for job in ["plugin_candidate", *(f"qol_tray_{platform}_candidate" for platform in PLATFORMS)]:
            with self.subTest(job=job):
                self.assertIn("persist-credentials: false", job_section("release-lane.yml", job))

    def test_plugin_release_builds_run_bash_on_windows(self):
        for job in ["plugin_candidate", "qol_tray_windows_candidate"]:
            with self.subTest(job=job):
                self.assertIn("    defaults:\n      run:\n        shell: bash\n", job_section("release-lane.yml", job))

    def test_plugins_publish_no_github_release(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text()

        self.assertNotIn("gh release", workflow)
        self.assertNotIn("contents: write", workflow)

    def test_plugin_registry_push_waits_for_every_target_file(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        attest = workflow.split("  attest:\n", 1)[1].split("\n  registry:\n", 1)[0]
        self.assertIn("needs: setup", attest)
        self.assertLess(
            attest.index("release_candidate.py require-release-files"),
            attest.index("- name: Attest release files"),
        )
        trusted = named_step(attest, "Checkout release scripts from main", "      ")
        for contract in ["ref: main", "path: trusted", "sparse-checkout: |\n            .github/scripts\n            libs/conventions/src", "persist-credentials: false"]:
            with self.subTest(contract=contract):
                self.assertIn(contract, trusted)
        self.assertLess(attest.index("- name: Checkout release scripts from main"), attest.index("release_candidate.py require-release-files"))
        self.assertIn("python trusted/.github/scripts/release_candidate.py require-release-files", attest)
        self.assertNotIn("python .github/scripts/", attest)
        self.assertIn('--os "${LANE_OS}"', named_step(attest, "Require every target", "      "))
        self.assertIn("fail-fast: false", attest)
        registry = workflow.split("  registry:\n", 1)[1].split("  index:\n", 1)[0]
        self.assertIn("needs: attest", registry)
        self.assertLess(
            registry.index("- name: Download release files"),
            registry.index("- name: Require every target"),
        )
        self.assertLess(
            registry.index("- name: Require every target"),
            registry.index("- name: Push registry artifact"),
        )
        require = named_step(registry, "Require every target", "      ")
        self.assertIn("python trusted/.github/scripts/release_candidate.py require-release-files", require)
        self.assertIn("--root source", require)
        self.assertIn('--os "${RELEASE_OS}"', require)
        self.assertIn("packages: write", registry)
        source = named_step(registry, "Checkout the release source", "      ")
        for contract in ["ref: ${{ env.RELEASE_REF }}", "path: source", "persist-credentials: false"]:
            with self.subTest(contract=contract):
                self.assertIn(contract, source)
        self.assertEqual(registry.count("RELEASE_REF"), 1)
        self.assertIn("working-directory: source", push_source(registry))
        self.assertNotIn("working-directory: source", named_step(registry, "Build registry tool", "      "))
        checkout = named_step(registry, "Checkout the registry tool from main", "      ")
        for contract in ["ref: main", "path: trusted", "persist-credentials: false"]:
            with self.subTest(contract=contract):
                self.assertIn(contract, checkout)
        self.assertNotIn("sparse-checkout", checkout)
        self.assertIn("uses: ./trusted/.github/actions/rust-setup", registry)
        self.assertIn("workspace: trusted", registry)
        self.assertIn("working-directory: trusted", named_step(registry, "Build registry tool", "      "))
        self.assertNotIn("uses: ./.github/actions/rust-setup", registry)
        self.assertIn("../trusted/target/debug/qol-plugin-registry push", push_source(registry))
        self.assertIn("--files ../release_files", push_source(registry))
        push = named_step(registry, "Push registry artifact", "      ")
        for contract in [
            "set -euo pipefail",
            '--registry "ghcr.io/${GITHUB_REPOSITORY_OWNER}/plugins"',
            '--tag "${RELEASE_TAG}-${RELEASE_OS}" --files ../release_files',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, push)

    def test_plugin_releases_attest_the_files_before_the_registry_push(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        attest = workflow.split("  attest:\n", 1)[1].split("\n  registry:\n", 1)[0]
        self.assertIn("needs: setup", attest)
        self.assertIn("actions/attest-build-provenance@", attest)
        self.assertIn("subject-path: release_files/*", attest)
        named_step(attest, "Require every target", "      ")
        self.assertIn("retention-days: 90", named_step(attest, "Upload release files", "      "))
        self.assertNotIn("cargo", attest)
        registry = workflow.split("  registry:\n", 1)[1].split("\n  index:\n", 1)[0]
        self.assertIn("needs: attest", registry)
        self.assertIn("persist-credentials: false", registry)
        self.assertIn("name: release-${{ env.RELEASE_TAG }}-${{ matrix.os }}", attest)
        self.assertIn("pattern: release-${{ env.RELEASE_TAG }}-*", registry)
        self.assertNotIn("id-token", registry)
        self.assertNotIn("run-id:", registry)
        build = named_step(registry, "Build registry tool", "      ")
        self.assertNotIn("token", build)
        lane = workflow_text("release-lane.yml")
        self.assertIn('gh workflow run release.yml --ref "${tag}" -f tag="${tag}" -f os="${LANE_OS}"', lane)
        self.assertNotIn("gh workflow run release.yml --ref main", lane)
        self.assertNotIn("gh workflow run release.yml", workflow_text("plugin-version.yml"))

    def test_a_plugin_release_waits_for_no_other_platform(self):
        dispatch = job_section("release-lane.yml", "dispatch")
        self.assertIn("needs: [check, attest]", dispatch)
        self.assertIn("LANE_TAGS: ${{ needs.check.outputs.tags }}", dispatch)
        self.assertIn('read -r -a tags <<< "${LANE_TAGS}"', dispatch)
        self.assertNotIn("ready_plugins", workflow_text("release-lane.yml"))
        release = workflow_text("release.yml")
        head = release.split("\njobs:\n", 1)[0]
        self.assertIn("      os:\n", head)
        self.assertIn("        options: [linux, macos, windows]\n", head)
        self.assertIn("  group: plugin-release-${{ inputs.tag || github.ref_name }}-${{ inputs.os }}\n", head)
        self.assertIn("  RELEASE_OS: ${{ inputs.os }}\n", head)
        verify = named_step(job_section("release.yml", "setup"), "Verify exact release candidate", "      ")
        self.assertIn('--os "${RELEASE_OS}"', verify)

    def test_the_index_verifies_plugin_and_host_provenance(self):
        workflow = (ROOT / ".github/workflows/plugin-index.yml").read_text()
        self.assertLess(workflow.index("fetch-depth: 0"), workflow.index("- name: Build index"))
        self.assertIn("--host-provenance-workflow .github/workflows/qol-tray-host-publish.yml", workflow)
        self.assertIn("--plugin-provenance-workflow .github/workflows/release.yml", workflow)
        self.assertNotIn("--provenance-workflow ", workflow)
        build = workflow.split("  build:\n", 1)[1].split("  sign:\n", 1)[0]
        fail = named_step(build, "Fail when a version is left out", "      ")
        self.assertIn("version(s) were left out", fail)

    def test_registry_tool_compiles_in_a_step_that_holds_no_token(self):
        jobs = {
            "release.yml": ("  registry:\n", "  index:\n"),
            "plugin-index.yml": ("  build:\n", "  sign:\n"),
            "plugin-registry-backfill.yml": ("  backfill:\n", "  index:\n"),
            "platform-ci.yml": ("  registry-tool:\n", "  supersede:\n"),
        }
        for name, (begin, finish) in jobs.items():
            with self.subTest(workflow=name):
                workflow = (ROOT / ".github/workflows" / name).read_text()
                job = workflow.split(begin, 1)[1].split(finish, 1)[0]
                self.assertIn("persist-credentials: false", job)
                self.assertIn("cache-key: plugin-registry", job)
                self.assertIn('system-dependencies: "false"', job)
                self.assertIn("RUSTFLAGS: -D warnings -C link-arg=-fuse-ld=lld", job)
                self.assertNotIn("actions: write", job)
                build = named_step(job, "Build registry tool", "      ")
                self.assertIn("cargo build --locked -p qol-plugin-registry", build)
                self.assertNotIn("github.token", build)
                self.assertNotIn("secrets.", build)
                self.assertEqual(job.count("cargo "), 1)

    def test_plugin_release_refreshes_the_signed_index(self):
        release = (ROOT / ".github/workflows/release.yml").read_text()
        dispatch = release.split("  index:\n", 1)[1]
        self.assertIn("needs: registry", dispatch)
        self.assertIn("actions: write", dispatch)
        self.assertIn("gh workflow run plugin-index.yml --ref main", dispatch)

        workflow = (ROOT / ".github/workflows/plugin-index.yml").read_text()
        build = workflow.split("  build:\n", 1)[1].split("  sign:\n", 1)[0]
        sign = workflow.split("  sign:\n", 1)[1].split("  deploy:\n", 1)[0]
        deploy = workflow.split("  deploy:\n", 1)[1]
        self.assertIn("cancel-in-progress: false", workflow)
        self.assertIn("if: github.ref == 'refs/heads/main'", build)
        self.assertNotIn("environment:", build)
        self.assertNotIn("secrets.", build)
        self.assertIn("needs: build", sign)
        self.assertIn("if: ${{ !cancelled() && needs.build.outputs.changed == 'true' }}", sign)
        self.assertIn("name: plugin-index\n      deployment: false", sign)
        compare = named_step(build, "Compare with the deployed index", "      ")
        self.assertIn("jq -S 'del(.serial)' index.json", compare)
        self.assertIn("secrets.PLUGIN_INDEX_MINISIGN_KEY", sign)
        self.assertIn("-x site/plugins/index.json.minisig", sign)
        for job in (build, sign):
            self.assertNotIn("pages: write", job)
        self.assertIn("needs: sign", deploy)
        self.assertIn("pages: write", deploy)
        self.assertNotIn("secrets.", deploy)

    def test_plugin_index_signs_in_a_job_that_compiles_nothing(self):
        workflow = (ROOT / ".github/workflows/plugin-index.yml").read_text()
        build = workflow.split("  build:\n", 1)[1].split("  sign:\n", 1)[0]
        sign = workflow.split("  sign:\n", 1)[1].split("  deploy:\n", 1)[0]
        public_key = re.search(r"^  PUBLIC_KEY: (\S+)$", workflow, re.MULTILINE).group(1)
        self.assertTrue((ROOT / public_key).is_file(), public_key)
        self.assertNotIn("apt-get", workflow)

        index = named_step(build, "Build index", "      ")
        for contract in [
            "set -euo pipefail",
            '--public-key "${PUBLIC_KEY}"',
            '--previous-url "${INDEX_URL}"',
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, index)

        for compiles in ["cargo", "rust-setup", "github.token"]:
            with self.subTest(compiles=compiles):
                self.assertNotIn(compiles, sign)
        self.assertIn(str(Path(public_key).parent), sign)
        install = named_step(sign, "Install minisign", "      ")
        self.assertIn("sha256sum --check --strict", install)
        signing = named_step(sign, "Sign index", "      ")
        self.assertIn("trap 'rm -f \"${key}\"' EXIT", signing)
        self.assertIn("< /dev/null", signing)
        verify = named_step(sign, "Verify with the key the tray ships", "      ")
        self.assertIn('minisign -V -p "${PUBLIC_KEY}" -m site/plugins/index.json', verify)
        bundle = named_step(sign, "Bundle the signature with the index", "      ")
        self.assertIn("> site/plugins/index.signed.json", bundle)
        self.assertIn("jq -j .index site/plugins/index.signed.json | cmp - site/plugins/index.json", bundle)
        self.assertIn(
            "jq -j .signature site/plugins/index.signed.json | cmp - site/plugins/index.json.minisig",
            bundle,
        )
        self.assertRegex(build, r"INDEX_URL: [^\n]+/plugins/index\.signed\.json\n")

        secret_steps = [step for step in workflow.split("\n      - ") if "secrets." in step]
        self.assertEqual(len(secret_steps), 1)
        self.assertIn("name: Sign index", secret_steps[0])
        order = [
            "- name: Install minisign",
            "actions/download-artifact",
            "- name: Sign index",
            "- name: Verify with the key the tray ships",
            "- name: Bundle the signature with the index",
            "actions/upload-pages-artifact",
        ]
        positions = [sign.index(marker) for marker in order]
        self.assertEqual(positions, sorted(positions))

    def test_plugin_index_fails_after_publishing_when_a_version_is_left_out(self):
        workflow = (ROOT / ".github/workflows/plugin-index.yml").read_text()
        build = workflow.split("  build:\n", 1)[1].split("  sign:\n", 1)[0]
        deploy = workflow.split("  deploy:\n", 1)[1].split("  registry:\n", 1)[0]
        registry = workflow.split("  registry:\n", 1)[1]
        for job in (deploy, registry):
            self.assertIn("if: ${{ !cancelled() && needs.sign.result == 'success' }}", job)
        fail = named_step(build, "Fail when a version is left out", "      ")
        self.assertIn("if: steps.index.outputs.left_out != '0'", fail)
        self.assertIn("exit 1", fail)
        self.assertGreater(build.index("- name: Fail when a version is left out"), build.index("actions/upload-artifact"))
        index = named_step(build, "Build index", "      ")
        self.assertIn("id: index", index)
        script = textwrap.dedent(index.split("        run: |\n", 1)[1])
        listed = "host linux 3.116.4 (2 versions)"
        warned = "::warning::qol-tray-windows-v3.116.5 is left out of the index: too big"
        for printed, left_out in [(listed, "0"), (f"{listed}\n{warned}\n{warned}", "2")]:
            with self.subTest(left_out=left_out), tempfile.TemporaryDirectory() as temp:
                tool = Path(temp) / "target" / "debug"
                tool.mkdir(parents=True)
                fake_command(tool, "qol-plugin-registry", f"cat <<'OUT'\n{printed}\nOUT")
                output = Path(temp) / "output"
                result = subprocess.run(
                    ["bash", "-e", "-c", script],
                    cwd=temp,
                    capture_output=True,
                    text=True,
                    env={
                        **os.environ,
                        "GITHUB_OUTPUT": str(output),
                        "GITHUB_STEP_SUMMARY": str(Path(temp) / "summary"),
                        "GITHUB_REPOSITORY_OWNER": "qol-tools",
                        "GITHUB_REPOSITORY": "qol-tools/qol",
                        "PUBLIC_KEY": "key.pub",
                        "INDEX_URL": "https://example.invalid/index.signed.json",
                    },
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(f"left_out={left_out}\n", output.read_text())

    def test_tray_release_skips_a_tag_that_is_already_published(self):
        workflow = (ROOT / ".github/workflows/qol-tray-release.yml").read_text()
        self.assertIn("group: qol-tray-release-${{ inputs.tag || github.ref_name }}", workflow)
        gate = workflow.split("  gate:\n", 1)[1].split("\n  release:\n", 1)[0]
        release = workflow.split("\n  release:\n", 1)[1]
        self.assertIn("published: ${{ steps.existing.outputs.published }}", gate)
        self.assertIn("if: needs.gate.outputs.published != 'true'", release.split("    steps:\n", 1)[0])
        steps = gate.split("\n      - ")[1:]
        self.assertTrue(steps[0].startswith("name: Check for a published release\n"))
        for step in steps[1:]:
            with self.subTest(step=step.splitlines()[0]):
                self.assertIn("if: steps.existing.outputs.published != 'true'", step)
        existing = named_step(gate, "Check for a published release", "      ")
        self.assertIn("shell: bash", existing)
        script = textwrap.dedent(existing.split("        run: |\n", 1)[1])
        cases = [
            ("echo false", True, True),
            ("echo true", True, False),
            ("echo 'release not found' >&2; exit 1", True, False),
            ("echo 'HTTP 502: Bad Gateway' >&2; exit 1", False, False),
        ]
        for gh, passes, published in cases:
            with self.subTest(gh=gh), tempfile.TemporaryDirectory() as temp:
                fake_command(temp, "gh", gh)
                output = Path(temp) / "output"
                output.touch()
                result = subprocess.run(
                    ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", script],
                    capture_output=True,
                    text=True,
                    env={
                        **os.environ,
                        "PATH": f"{temp}:{os.environ['PATH']}",
                        "RELEASE_TAG": "qol-tray-v3.116.5",
                        "RUNNER_TEMP": temp,
                        "GITHUB_OUTPUT": str(output),
                    },
                )
                self.assertEqual(result.returncode == 0, passes, result.stdout + result.stderr)
                self.assertEqual("published=true" in output.read_text(), published)

    def test_previous_tray_release_fails_when_releases_cannot_be_listed(self):
        workflow = (ROOT / ".github/workflows/qol-tray-release.yml").read_text()
        step = named_step(workflow, "Find previous tray release", "      ")
        self.assertIn("shell: bash", step)
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        listed = "printf 'qol-tray-v3.116.5\\nlauncher-v1.4.0\\nqol-tray-v3.116.4\\nqol-tray-v3.9.0\\n'"
        newer = "printf 'qol-tray-v3.117.0\\nqol-tray-v3.116.4\\nlauncher-v9.0.0\\n'"
        cases = [
            (listed, True, "qol-tray-v3.116.4", "true"),
            ("printf 'launcher-v1.4.0\\n'", True, "", "true"),
            (newer, True, "qol-tray-v3.116.4", "false"),
            ("echo 'HTTP 502: Bad Gateway' >&2; exit 1", False, None, None),
        ]
        for gh, passes, previous, latest in cases:
            with self.subTest(gh=gh), tempfile.TemporaryDirectory() as temp:
                fake_command(temp, "gh", gh)
                output = Path(temp) / "output"
                output.touch()
                result = subprocess.run(
                    ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", script],
                    capture_output=True,
                    text=True,
                    env={
                        **os.environ,
                        "PATH": f"{temp}:{os.environ['PATH']}",
                        "RELEASE_TAG": "qol-tray-v3.116.5",
                        "GITHUB_OUTPUT": str(output),
                    },
                )
                self.assertEqual(result.returncode == 0, passes, result.stdout + result.stderr)
                if passes:
                    self.assertEqual(output.read_text(), f"tag={previous}\nlatest={latest}\n")

    def test_registry_backfill_pushes_only_from_main(self):
        workflow = (ROOT / ".github/workflows/plugin-registry-backfill.yml").read_text()
        backfill = workflow.split("  backfill:\n", 1)[1].split("  index:\n", 1)[0]
        dispatch = workflow.split("  index:\n", 1)[1]
        self.assertIn("if: github.ref == 'refs/heads/main'", backfill)
        self.assertIn("packages: write", backfill)
        self.assertIn("fetch-depth: 0", backfill)
        self.assertIn("needs: backfill", dispatch)
        self.assertIn("actions: write", dispatch)
        self.assertNotIn("cargo", dispatch)

    def test_the_tray_release_claims_latest_only_as_the_previous_step_decided(self):
        workflow = (ROOT / ".github/workflows/qol-tray-release.yml").read_text()

        for contract in [
            'gh release edit "${RELEASE_TAG}" --draft=false --latest="${LATEST}"',
            "LATEST: ${{ steps.previous.outputs.latest }}",
            "make_latest: ${{ steps.previous.outputs.latest }}",
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, workflow)
        self.assertNotIn("--latest=true", workflow)

    def test_tray_release_notes_list_only_the_changes_released_for_the_tray(self):
        workflow = (ROOT / ".github/workflows/qol-tray-release.yml").read_text()
        release = workflow.split("  release:\n", 1)[1]
        source = release.split("      - uses: actions/checkout@", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("path: source", source)
        self.assertIn("fetch-depth: 0", source)
        notes = named_step(release, "Write user-facing release notes", "      ")
        unguarded, guarded = notes.split('if [[ -n "${PREVIOUS_TAG}" ]]; then\n', 1)
        guarded = guarded.split("\n          fi\n", 1)[0]
        for contract, text in [
            ("filter=(--root source)", unguarded),
            ('filter+=(--unit qol-tray --range "${PREVIOUS_TAG}..${RELEASE_TAG}")', guarded),
            ('python3 source/.github/scripts/release_notes.py "${filter[@]}"', notes),
        ]:
            with self.subTest(contract=contract):
                self.assertIn(contract, text)

    def test_release_creation_steps_carry_an_explicit_latest_policy(self):
        for workflow_path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            with self.subTest(workflow=workflow_path.name):
                workflow = workflow_path.read_text()
                lines = workflow.splitlines()
                for index, line in enumerate(lines):
                    if "gh release create" in line:
                        self.assertIn(
                            "--latest",
                            line,
                            f"release creation must carry an explicit latest flag: "
                            f"{workflow_path.name}:{index + 1}",
                        )
                    if "action-gh-release" in line:
                        block = lines[index + 1 : index + 12]
                        self.assertTrue(
                            any("make_latest:" in b for b in block),
                            f"action-gh-release step must declare make_latest: "
                            f"{workflow_path.name}:{index + 1}",
                        )


if __name__ == "__main__":
    unittest.main()
