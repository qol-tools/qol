import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))

import own_machine  # noqa: E402

REPO = "o/r"
SHA = "c" * 40
MAIN_OID = "a" * 40


def head(repo: str | None = REPO, ref: str = "feature") -> dict:
    return {"repo": {"full_name": repo} if repo else None, "ref": ref}


def pull(pulled: dict, author: str | None = "User") -> dict:
    return {"head": pulled, "user": {"type": author} if author else None}


def entry(position: int, oid: str, base: str) -> dict:
    return {
        "position": position,
        "state": "AWAITING_CHECKS",
        "oid": oid,
        "base": base,
        "number": 100 + position,
        "title": "fix: x",
        "branch": "x",
    }


def lock(*packages: tuple[str, str, str | None], member: str = "1.0.0") -> str:
    entries = [f'[[package]]\nname = "qol-tray"\nversion = "{member}"\n']
    for name, version, source in packages:
        entries.append(
            f'[[package]]\nname = "{name}"\nversion = "{version}"\nsource = "{source}"\nchecksum = "{name}-{version}"\n'
        )
    return "version = 4\n\n" + "\n".join(entries)


REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
GIT = "git+https://github.com/x/y?tag=v1#"
SERDE = ("serde", "1.0.0", REGISTRY)
PATCHED = ("core-text", "21.0.0", GIT + "1" * 40)


class DecideTests(unittest.TestCase):
    def decide(self, event: str, payload: dict, ref: str = "refs/heads/main") -> bool:
        with mock.patch.object(own_machine, "new_packages", return_value=[]):
            return own_machine.decide(event, payload, REPO, SHA, ref)

    def test_a_pull_request_runs_there_only_from_a_branch_of_this_repository(self):
        cases = [
            ("own branch", head(), True),
            ("a fork", head("x/r"), False),
            ("a deleted fork", head(None), False),
            ("a combined batch branch", head(ref="queue-batch/abc"), False),
            ("a merge queue branch", head(ref="gh-readonly-queue/main/pr-1-abc"), False),
            ("no ref", {"repo": {"full_name": REPO}}, False),
        ]
        for name, pulled, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(self.decide("pull_request", {"pull_request": pull(pulled)}), expected)

    def test_a_change_nobody_has_reviewed_from_a_bot_stays_on_githubs_machine(self):
        cases = [
            ("a person", pull(head()), True),
            ("a bot", pull(head(), "Bot"), False),
            ("an organization", pull(head(), "Organization"), False),
            ("an author that cannot be read", pull(head(), None), False),
            ("a person on a bot's branch", pull(head(ref="dependabot/cargo/serde-1.0")), False),
        ]
        for name, pulled, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(self.decide("pull_request", {"pull_request": pulled}), expected)

    def test_a_push_or_a_dispatch_runs_there_only_on_main(self):
        branches = ["feature", "dependabot/cargo/serde-1.0", "queue-batch/abc", "gh-readonly-queue/main/pr-1-abc"]
        for event in ["push", "workflow_dispatch"]:
            with self.subTest(event=event):
                self.assertTrue(self.decide(event, {}))
                for branch in branches:
                    self.assertFalse(self.decide(event, {}, f"refs/heads/{branch}"), branch)

    def test_a_follow_up_run_needs_a_push_to_main_of_this_repository(self):
        landed = {"event": "push", "head_branch": "main", "head_repository": {"full_name": REPO}}
        cases = [
            ({}, True),
            ({"event": "pull_request"}, False),
            ({"head_branch": "feature"}, False),
            ({"head_branch": "dependabot/cargo/serde-1.0"}, False),
            ({"event": "pull_request", "head_branch": "dependabot/cargo/serde-1.0", "actor": {"type": "Bot"}}, False),
            ({"head_repository": {"full_name": "x/r"}}, False),
        ]
        for change, expected in cases:
            with self.subTest(change=change):
                self.assertEqual(self.decide("workflow_run", {"workflow_run": {**landed, **change}}), expected)

    def test_every_other_event_stays_on_githubs_machine(self):
        for event in ["schedule", "pull_request_target", "issue_comment", ""]:
            with self.subTest(event=event):
                self.assertFalse(self.decide(event, {}))


class LockTests(unittest.TestCase):
    def decide(self, head_lock: str | Exception, parents: int = 2, pulled: dict | None = None) -> bool:
        def api(args):
            self.assertEqual(args, [f"repos/{REPO}/commits/{SHA}"])
            return {"parents": [{"sha": MAIN_OID}, {"sha": "b" * 40}][:parents]}

        def lock_text(_repo, ref):
            found = {MAIN_OID: lock(SERDE, PATCHED), SHA: head_lock}[ref]
            if isinstance(found, Exception):
                raise found
            return found

        with mock.patch.object(own_machine.queue_batch, "api", api):
            with mock.patch.object(own_machine, "lock_text", lock_text):
                with tempfile.TemporaryDirectory() as temp:
                    event = Path(temp) / "event.json"
                    event.write_text(json.dumps({"pull_request": pulled or pull(head())}))
                    with mock.patch("sys.stderr"):
                        return own_machine.decide_or_refuse("pull_request", str(event), REPO, SHA, "")

    def test_a_pull_request_that_brings_third_party_code_stays_on_githubs_machine(self):
        cases = [
            ("unchanged", lock(SERDE, PATCHED), True),
            ("only a workspace version", lock(SERDE, PATCHED, member="2.0.0"), True),
            ("a package removed", lock(SERDE), True),
            ("a package added", lock(SERDE, PATCHED, ("rand", "0.9.0", REGISTRY)), False),
            ("a package updated", lock(("serde", "1.0.1", REGISTRY), PATCHED), False),
            ("a package downgraded", lock(("serde", "0.9.0", REGISTRY), PATCHED), False),
            ("a second version", lock(SERDE, PATCHED, ("serde", "2.0.0", REGISTRY)), False),
            ("a moved git patch", lock(SERDE, ("core-text", "21.0.0", GIT + "2" * 40)), False),
            ("a path package now from a registry", lock(SERDE, PATCHED, ("ravif", "0.11.0", REGISTRY)), False),
        ]
        for name, head_lock, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(self.decide(head_lock), expected)

    def test_a_lock_that_cannot_be_read_stays_on_githubs_machine(self):
        cases = [
            ("the read failed", RuntimeError("HTTP 404"), {}),
            ("not toml", "[[package", {}),
            ("no packages", "version = 4\n", {}),
            ("not a merge commit", lock(SERDE, PATCHED), {"parents": 1}),
        ]
        for name, head_lock, changes in cases:
            with self.subTest(name=name):
                self.assertFalse(self.decide(head_lock, **changes))

    def test_a_fork_is_refused_without_reading_its_lock(self):
        with mock.patch.object(own_machine, "new_packages", side_effect=AssertionError("read the lock")):
            payload = {"pull_request": pull(head("x/r"))}
            self.assertFalse(own_machine.decide("pull_request", payload, REPO, SHA, ""))

    def test_the_lock_is_read_whole_at_the_asked_commit(self):
        done = mock.Mock(returncode=0, stdout="version = 4\n")
        with mock.patch.object(own_machine.subprocess, "run", return_value=done) as run:
            self.assertEqual(own_machine.lock_text(REPO, SHA), "version = 4\n")
        self.assertEqual(
            run.call_args.args[0],
            ["gh", "api", "-H", "Accept: application/vnd.github.raw+json", f"repos/{REPO}/contents/Cargo.lock?ref={SHA}"],
        )
        with mock.patch.object(own_machine.subprocess, "run", return_value=mock.Mock(returncode=1, stderr="HTTP 404")):
            with self.assertRaises(RuntimeError):
                own_machine.lock_text(REPO, SHA)


class MergeGroupTests(unittest.TestCase):
    def decide(self, heads: dict[int, dict], sha: str = SHA, merged: bool = True) -> bool:
        entries = [entry(1, "b" * 40, MAIN_OID), entry(2, SHA, "b" * 40), entry(3, "d" * 40, SHA)]

        def api(args):
            number = int(args[0].rsplit("/", 1)[1])
            if number not in heads:
                raise RuntimeError("HTTP 404")
            return {"head": heads[number]}

        with mock.patch.object(own_machine.queue_batch, "live_entries", return_value=entries):
            with mock.patch.object(own_machine.queue_batch, "merged", return_value=merged):
                with mock.patch.object(own_machine.queue_batch, "api", api):
                    with tempfile.TemporaryDirectory() as temp:
                        event = Path(temp) / "event.json"
                        event.write_text("{}")
                        with mock.patch("sys.stderr"):
                            return own_machine.decide_or_refuse("merge_group", str(event), REPO, sha, "")

    def test_every_pull_request_the_commit_holds_must_be_from_this_repository(self):
        own = {101: head(), 102: head()}
        self.assertTrue(self.decide(own))
        self.assertTrue(self.decide({**own, 101: head(ref="dependabot/cargo/serde-1.0")}), "queued after its review")
        for number in (101, 102):
            for name, pulled in [("a fork", head("x/r")), ("a combined batch", head(ref="queue-batch/a"))]:
                with self.subTest(number=number, name=name):
                    self.assertFalse(self.decide({**own, number: pulled}))

    def test_an_entry_behind_the_commit_does_not_decide_it(self):
        self.assertTrue(self.decide({101: head(), 102: head(), 103: head("x/r")}))

    def test_what_cannot_be_read_stays_on_githubs_machine(self):
        own = {101: head(), 102: head()}
        cases = [
            ("one pull request cannot be read", {102: head()}, {}),
            ("the entry left the queue", own, {"sha": "e" * 40}),
            ("the queue commit does not reach main", own, {"merged": False}),
        ]
        for name, heads, changes in cases:
            with self.subTest(name=name):
                self.assertFalse(self.decide(heads, **changes))


class OutputTests(unittest.TestCase):
    def output(self, payload: str | None) -> str:
        with tempfile.TemporaryDirectory() as temp:
            event = Path(temp) / "event.json"
            if payload is not None:
                event.write_text(payload)
            output = Path(temp) / "output"
            environment = {
                "GITHUB_EVENT_NAME": "pull_request",
                "GITHUB_EVENT_PATH": str(event),
                "GITHUB_REPOSITORY": REPO,
                "GITHUB_OUTPUT": str(output),
            }
            with mock.patch.dict("os.environ", environment):
                with mock.patch("sys.stdout"), mock.patch("sys.stderr"):
                    with mock.patch.object(own_machine, "new_packages", return_value=[]):
                        self.assertEqual(own_machine.main(), 0)
            return output.read_text()

    def test_writes_the_answer_and_refuses_what_it_cannot_read(self):
        own = json.dumps({"pull_request": pull(head())})
        cases = [(own, "true"), (None, "false"), ("not json", "false"), ("{}", "false"), ("[]", "false")]
        for payload, expected in cases:
            with self.subTest(payload=payload):
                self.assertEqual(self.output(payload), f"own_machine={expected}\n")


if __name__ == "__main__":
    unittest.main()
