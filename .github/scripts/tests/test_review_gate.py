import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
_SPEC = importlib.util.spec_from_file_location("review_gate", SCRIPTS / "review_gate.py")
gate = importlib.util.module_from_spec(_SPEC)
sys.modules["review_gate"] = gate
_SPEC.loader.exec_module(gate)

SHA = "1f8c4b72353946d1433cb338fd46c3e9c09a0432"
OTHER = "0719d4cc4" + "0" * 31
FULL_SHA_REASON = "name the full 40-character head commit the override is for: `/review-override <sha>`."
BOT = {"login": "github-actions[bot]"}
RUN_ID = "9001"
OWNER = {"login": "KMRH47"}
COMMAND_ID = 501
UNEDITED = {"lastEditedAt": None, "editor": None, "includesCreatedEdit": False}


def comment(body: str, user: dict = BOT, url: str = "https://github.com/o/r/pull/7#issuecomment-1", comment_id: int = 1, **changes) -> dict:
    return {"id": comment_id, "node_id": f"IC_{comment_id}", "user": user, "body": body, "html_url": url, **UNEDITED, **changes}


def command(sha: str = SHA, user: dict = OWNER, note: str = "", **changes) -> dict:
    return comment(f"/review-override {sha}{note}", user=user, comment_id=COMMAND_ID, **changes)


def override_run(**changes) -> dict:
    honest = {
        "id": int(RUN_ID),
        "path": ".github/workflows/review-override.yml",
        "event": "issue_comment",
        "triggering_actor": {"login": "KMRH47"},
        "status": "in_progress",
        "display_title": f"review override for comment {COMMAND_ID}",
    }
    return {**honest, **changes}


def lookup_of(*runs: dict):
    by_id = {str(item["id"]): item for item in runs}

    def lookup(repo: str, run_id: str) -> dict:
        if run_id not in by_id:
            raise RuntimeError(f"HTTP 404 run {run_id}")
        return by_id[run_id]

    return lookup


def run(run_id: int, status: str = "completed", conclusion: str | None = "failure", workflow: int = 1) -> dict:
    return {"id": run_id, "workflow_id": workflow, "status": status, "conclusion": conclusion, "html_url": f"https://x/runs/{run_id}"}


class OverrideRecordTests(unittest.TestCase):
    def test_only_the_bots_record_for_this_head_counts(self):
        entries = [
            command(),
            comment(gate.record(OTHER, "KMRH47", RUN_ID)),
            comment(gate.record(SHA, "KMRH47", RUN_ID), user={"login": "KMRH47"}),
            comment(f"<!-- qol-code-review -->\n\n{gate.record(SHA, 'KMRH47', RUN_ID)}"),
            comment("ordinary comment"),
        ]
        lookup = lookup_of(override_run())
        self.assertIsNone(gate.override_for(entries, SHA, "o/r", lookup))
        found = gate.override_for([*entries, comment(gate.record(SHA, "KMRH47", RUN_ID), url="https://c/9")], SHA, "o/r", lookup)
        self.assertEqual(found, {"actor": "KMRH47", "url": "https://c/9"})

    def test_the_record_names_the_owner_the_commit_and_the_run(self):
        body = gate.record(SHA, "KMRH47", RUN_ID)
        self.assertTrue(body.startswith(f"<!-- qol-review-override {SHA} KMRH47 {RUN_ID} -->\n"))
        self.assertIn("@KMRH47 passed the review of `1f8c4b7`", body)

    def test_a_record_without_a_run_id_is_refused(self):
        old = f"<!-- qol-review-override {SHA} KMRH47 -->\n\n> [!NOTE]\n"
        self.assertIsNone(gate.override_for([command(), comment(old)], SHA, "o/r", lookup_of(override_run())))

    def test_a_record_naming_a_run_that_is_not_the_owners_override_is_refused(self):
        for label, run_changes in [
            ("another workflow", {"path": ".github/workflows/evil.yml"}),
            ("another event", {"event": "pull_request"}),
            ("another actor", {"triggering_actor": {"login": "someone"}}),
            ("no actor", {"triggering_actor": None}),
        ]:
            with self.subTest(label):
                entries = [command(), comment(gate.record(SHA, "KMRH47", RUN_ID))]
                self.assertIsNone(gate.override_for(entries, SHA, "o/r", lookup_of(override_run(**run_changes))))

    def test_a_record_the_owner_did_not_ask_for_on_this_pull_request_is_refused(self):
        posted = comment(gate.record(SHA, "KMRH47", RUN_ID))
        for label, entries in [
            ("no command", [posted]),
            ("a command for another commit", [command(OTHER), posted]),
            ("a command from someone else", [command(user={"login": "someone"}), posted]),
            ("a command the bot wrote", [command(user=BOT), posted]),
            ("a command after the record", [posted, command()]),
            ("a command with words after the commit", [command(note=" please"), posted]),
            ("a command below other words", [comment(f"see\n/review-override {SHA}", user=OWNER), posted]),
        ]:
            with self.subTest(label):
                self.assertIsNone(gate.override_for(entries, SHA, "o/r", lookup_of(override_run())))

    def test_a_record_naming_a_run_that_does_not_exist_is_refused(self):
        entries = [command(), comment(gate.record(SHA, "KMRH47", "424242"))]
        self.assertIsNone(gate.override_for(entries, SHA, "o/r", lookup_of(override_run())))

    def test_the_honest_record_is_accepted_in_progress_completed_and_rerun(self):
        entries = [command(note="\nRound 130 picked the squeezed rows."), comment(gate.record(SHA, "KMRH47", RUN_ID), url="https://c/4")]
        for changes in [{}, {"status": "completed"}, {"status": "completed", "run_attempt": 2}]:
            with self.subTest(changes=changes):
                found = gate.override_for(entries, SHA, "o/r", lookup_of(override_run(**changes)))
                self.assertEqual(found, {"actor": "KMRH47", "url": "https://c/4"})

    def test_a_refused_record_does_not_hide_an_older_honest_one(self):
        forged = comment(gate.record(SHA, "KMRH47", "7777"), url="https://c/forged")
        honest = comment(gate.record(SHA, "KMRH47", RUN_ID), url="https://c/honest")
        lookup = lookup_of(override_run(), override_run(id=7777, path=".github/workflows/evil.yml"))
        self.assertEqual(gate.override_for([command(), honest, forged], SHA, "o/r", lookup), {"actor": "KMRH47", "url": "https://c/honest"})

    def test_an_owner_command_another_account_edited_is_refused(self):
        posted = comment(gate.record(SHA, "KMRH47", RUN_ID))
        for label, changes in [
            ("edited", {"lastEditedAt": "2026-11-16T10:00:00Z", "editor": {"login": "kmrh47-agents"}}),
            ("edited time only", {"lastEditedAt": "2026-11-16T10:00:00Z"}),
            ("editor only", {"editor": {"login": "kmrh47-agents"}}),
            ("created with an edit", {"includesCreatedEdit": True}),
        ]:
            with self.subTest(label):
                self.assertIsNone(gate.override_for([command(**changes), posted], SHA, "o/r", lookup_of(override_run())))

    def test_an_owner_command_without_edit_fields_is_refused(self):
        posted = comment(gate.record(SHA, "KMRH47", RUN_ID))
        for field in ["lastEditedAt", "editor", "includesCreatedEdit"]:
            with self.subTest(field=field):
                bare = {key: value for key, value in command().items() if key != field}
                self.assertIsNone(gate.override_for([bare, posted], SHA, "o/r", lookup_of(override_run())))

    def test_a_record_naming_an_override_run_of_another_comment_is_refused(self):
        entries = [command(), comment(gate.record(SHA, "KMRH47", RUN_ID))]
        for label, run_changes in [
            ("a comment on another pull request", {"display_title": "review override for comment 999"}),
            ("a comment by someone else here", {"display_title": "review override for comment 1"}),
            ("a run named before the binding", {"display_title": "Bump the thing"}),
            ("no title", {"display_title": None}),
            ("a longer title", {"display_title": f"review override for comment {COMMAND_ID}0"}),
        ]:
            with self.subTest(label):
                self.assertIsNone(gate.override_for(entries, SHA, "o/r", lookup_of(override_run(**run_changes))))

    def test_a_record_naming_the_run_of_an_owner_command_for_another_commit_is_refused(self):
        entries = [command(OTHER), command(), comment(gate.record(SHA, "KMRH47", RUN_ID))]
        entries[0]["id"] = 502
        run_of_other = override_run(display_title="review override for comment 502")
        self.assertIsNone(gate.override_for(entries, SHA, "o/r", lookup_of(run_of_other)))

    def test_the_default_lookup_reads_the_run_from_the_actions_api(self):
        entries = [command(), comment(gate.record(SHA, "KMRH47", RUN_ID), url="https://c/5")]
        with mock.patch.object(gate, "gh_json", return_value=override_run()) as gh_json:
            found = gate.override_for(entries, SHA, "o/r")
        gh_json.assert_called_once_with([f"repos/o/r/actions/runs/{RUN_ID}"])
        self.assertEqual(found, {"actor": "KMRH47", "url": "https://c/5"})


class CommentsTests(unittest.TestCase):
    def test_owner_comments_carry_their_edit_fields_from_graphql(self):
        rest = [
            {"id": 1, "node_id": "IC_1", "user": BOT, "body": "review"},
            {"id": 501, "node_id": "IC_501", "user": OWNER, "body": f"/review-override {SHA}"},
            {"id": 502, "node_id": "IC_502", "user": OWNER, "body": "thanks"},
        ]
        edits = {
            "data": {
                "nodes": [
                    {"id": "IC_501", "lastEditedAt": "2026-11-16T10:00:00Z", "editor": {"login": "kmrh47-agents"}, "includesCreatedEdit": False},
                    {"id": "IC_502", **UNEDITED},
                ]
            }
        }
        with (
            mock.patch.object(gate, "gh", return_value=gate.json.dumps([rest])),
            mock.patch.object(gate, "gh_json", return_value=edits) as gh_json,
        ):
            found = gate.comments("o/r", "7")
        args = gh_json.call_args.args[0]
        self.assertEqual(args[0], "graphql")
        self.assertIn("ids[]=IC_501", args)
        self.assertIn("ids[]=IC_502", args)
        self.assertNotIn("ids[]=IC_1", args)
        self.assertEqual(found[1]["lastEditedAt"], "2026-11-16T10:00:00Z")
        self.assertEqual(found[1]["editor"], {"login": "kmrh47-agents"})
        self.assertIsNone(found[2]["lastEditedAt"])
        self.assertNotIn("lastEditedAt", found[0])

    def test_without_owner_comments_graphql_is_not_asked(self):
        with (
            mock.patch.object(gate, "gh", return_value=gate.json.dumps([[{"id": 1, "node_id": "IC_1", "user": BOT, "body": "x"}]])),
            mock.patch.object(gate, "gh_json") as gh_json,
        ):
            self.assertEqual(len(gate.comments("o/r", "7")), 1)
        gh_json.assert_not_called()


class VerdictTests(unittest.TestCase):
    ENV = {"GITHUB_REPOSITORY": "o/r", "PR_NUMBER": "7", "HEAD_SHA": SHA, "EVENT": "pull_request", "BOT": "false", "BASE": "main"}

    def verdict(self, review: str, entries: list[dict] | None = None, live_base: str = "main", **env) -> tuple[int, str, str]:
        fetch = mock.Mock(return_value=entries or [])
        pull = mock.Mock(return_value={"base": {"ref": live_base}})
        with (
            tempfile.NamedTemporaryFile("r", suffix=".md") as summary,
            mock.patch.object(gate, "comments", fetch),
            mock.patch.object(gate, "gh_json", pull),
            mock.patch.object(gate, "run_of", lambda repo, run_id: override_run()),
        ):
            out = io.StringIO()
            with redirect_stdout(out):
                code = gate.verdict({**self.ENV, "VERDICT": review, **env}, summary.name)
            pull.assert_called_once_with(["repos/o/r/pulls/7"])
            return code, out.getvalue(), summary.read()

    def test_a_pass_verdict_a_queue_run_and_dependabot_pass_without_reading_comments(self):
        for review, env, reads_base in [("pass", {}, True), ("", {"EVENT": "merge_group"}, False), ("", {"BOT": "true"}, False)]:
            with (
                self.subTest(review=review, env=env),
                mock.patch.object(gate, "comments") as fetch,
                mock.patch.object(gate, "gh_json", return_value={"base": {"ref": "main"}}) as pull,
            ):
                with redirect_stdout(io.StringIO()):
                    self.assertEqual(gate.verdict({**self.ENV, "VERDICT": review, **env}, None), 0)
                fetch.assert_not_called()
                self.assertEqual(pull.call_count, int(reads_base))

    def test_a_review_of_a_base_the_pull_request_left_fails_even_with_an_override(self):
        for review in ["pass", "conditional"]:
            with self.subTest(review=review):
                code, out, summary = self.verdict(review, [command(), comment(gate.record(SHA, "KMRH47", RUN_ID))], BASE="fix/stacked-base")
                self.assertEqual(code, 1)
                self.assertIn(
                    "::error::1f8c4b7 was reviewed against fix/stacked-base, and the base is now main. "
                    "Close and reopen the pull request, or push a commit, to review it against main.",
                    out,
                )
                self.assertEqual(summary, "")

    def test_a_bot_comment_with_the_old_record_shape_does_not_override(self):
        old = f"<!-- qol-review-override {SHA} KMRH47 -->\n\n> [!NOTE]\n"
        code, out, summary = self.verdict("conditional", [command(), comment(old)])
        self.assertEqual(code, 1)
        self.assertIn("the review verdict is conditional", out)
        self.assertEqual(summary, "")

    def test_a_record_without_the_owners_command_does_not_override(self):
        code, out, summary = self.verdict("conditional", [comment(gate.record(SHA, "KMRH47", RUN_ID))])
        self.assertEqual(code, 1)
        self.assertIn("the review verdict is conditional", out)
        self.assertEqual(summary, "")

    def test_a_record_naming_a_run_of_another_workflow_does_not_override(self):
        entries = [command(), comment(gate.record(SHA, "KMRH47", RUN_ID))]
        with mock.patch.object(gate, "run_of", lambda repo, run_id: override_run(path=".github/workflows/evil.yml")):
            fetch = mock.Mock(return_value=entries)
            with mock.patch.object(gate, "comments", fetch), mock.patch.object(gate, "gh_json", return_value={"base": {"ref": "main"}}):
                with redirect_stdout(io.StringIO()):
                    self.assertEqual(gate.verdict({**self.ENV, "VERDICT": "block"}, None), 1)

    def test_a_blocking_verdict_without_an_override_fails(self):
        for review in ["conditional", "block", ""]:
            with self.subTest(review=review):
                code, out, summary = self.verdict(review, [command(OTHER), comment(gate.record(OTHER, "KMRH47", RUN_ID))])
                self.assertEqual(code, 1)
                self.assertIn(f"the review verdict is {review or 'missing'}", out)
                self.assertEqual(summary, "")

    def test_a_review_that_ran_out_of_usage_holds_the_pull_request(self):
        code, out, summary = self.verdict("quota")
        self.assertEqual(code, 1)
        self.assertIn("::error::the review did not run because review usage ran out.", out)
        self.assertEqual(summary, "")

    def test_an_owner_override_passes_a_review_that_ran_out_of_usage(self):
        code, out, _ = self.verdict("quota", [command(), comment(gate.record(SHA, "KMRH47", RUN_ID), url="https://c/3")])
        self.assertEqual(code, 0)
        self.assertIn("@KMRH47 overrode the quota review verdict of 1f8c4b7: https://c/3", out)

    def test_an_owner_override_of_this_head_passes_and_is_recorded_in_the_check(self):
        code, out, summary = self.verdict("conditional", [command(), comment(gate.record(SHA, "KMRH47", RUN_ID), url="https://c/3")])
        self.assertEqual(code, 0)
        note = "@KMRH47 overrode the conditional review verdict of 1f8c4b7: https://c/3"
        self.assertIn(f"::notice title=Review override::{note}", out)
        self.assertEqual(summary, f"### Review override\n\n{note}\n")


class SupersededTests(unittest.TestCase):
    def end(self, runs: list[dict]) -> tuple[int, mock.Mock, mock.Mock]:
        cancel, sleep = mock.Mock(), mock.Mock()
        with mock.patch.object(gate, "review_runs", return_value=runs), mock.patch.object(gate, "cancel", cancel):
            with redirect_stdout(io.StringIO()):
                code = gate.end_if_superseded("o/r", SHA, "100", sleep)
        return code, cancel, sleep

    def test_a_run_a_newer_review_replaced_cancels_itself(self):
        code, cancel, sleep = self.end([run(100, "in_progress", None), run(101, "in_progress", None)])
        cancel.assert_called_once_with("o/r", "100")
        sleep.assert_called_once_with(gate.CANCEL_GRACE_SECONDS)
        self.assertEqual(code, 1)

    def test_the_newest_run_leaves_the_decision_to_the_verdict(self):
        code, cancel, _ = self.end([run(99), run(100, "in_progress", None)])
        cancel.assert_not_called()
        self.assertEqual(code, 0)


class FakeApi:
    def __init__(self, head: str = SHA, jobs: dict | None = None, review: list[dict] | None = None):
        self.head, self.jobs, self.review = head, jobs or {}, review or []
        self.calls: list[list[str]] = []
        self.statuses: dict[int, list[str]] = {}

    def gh_json(self, args: list[str]) -> dict:
        route = args[0]
        if route == "repos/o/r/pulls/7":
            return {"head": {"sha": self.head}}
        if route.endswith("/jobs?per_page=100"):
            return {"jobs": self.jobs[int(route.split("/")[-2])]}
        run_id = int(route.split("/")[-1])
        return {"status": self.statuses[run_id].pop(0)}

    def gh(self, args: list[str]) -> str:
        self.calls.append(args)
        return "{}"


class ReviewRunsTests(unittest.TestCase):
    def test_lists_the_pull_request_review_runs_of_the_commit(self):
        with mock.patch.object(gate, "gh_json", return_value={"workflow_runs": [run(6)]}) as gh_json:
            self.assertEqual(gate.review_runs("o/r", SHA), [run(6)])
        route = gh_json.call_args.args[0][0]
        self.assertTrue(route.startswith("repos/o/r/actions/workflows/claude-review.yml/runs?"))
        self.assertIn(f"head_sha={SHA}", route)
        self.assertIn("event=pull_request", route)


class ApplyOverrideTests(unittest.TestCase):
    NAMED = f"/review-override {SHA}"

    def apply(self, api: FakeApi, entries: list[dict], body: str = NAMED) -> tuple[int, mock.Mock, str]:
        sleep = mock.Mock()
        with (
            mock.patch.object(gate, "gh_json", api.gh_json),
            mock.patch.object(gate, "gh", api.gh),
            mock.patch.object(gate, "comments", return_value=entries),
            mock.patch.object(gate, "review_runs", return_value=api.review),
            mock.patch.object(gate, "run_of", lambda repo, run_id: override_run()),
        ):
            out = io.StringIO()
            with redirect_stdout(out):
                code = gate.apply_override("o/r", "7", body, "KMRH47", RUN_ID, sleep)
        return code, sleep, out.getvalue()

    def refusal(self, reason: str) -> list[str]:
        return ["--method", "POST", "repos/o/r/issues/7/comments", "-f", f"body=> [!WARNING]\n> **Review override refused** · {reason}\n"]

    def test_the_override_records_once_and_reruns_the_failed_verdict(self):
        api = FakeApi(
            review=[run(5, conclusion="cancelled"), run(6)],
            jobs={6: [{"id": 61, "name": "Review with qol-code-review"}, {"id": 62, "name": "claude review"}]},
        )
        api.statuses[6] = ["completed", "queued"]
        code, sleep, _ = self.apply(api, [], f"{self.NAMED}\nRound 130 picked the squeezed rows.")
        self.assertEqual(code, 0)
        self.assertEqual(
            api.calls,
            [
                ["--method", "POST", "repos/o/r/issues/7/comments", "-f", f"body={gate.record(SHA, 'KMRH47', RUN_ID)}"],
                ["--method", "POST", "repos/o/r/actions/jobs/62/rerun"],
            ],
        )
        self.assertEqual(sleep.call_count, 1)

    def test_a_second_override_does_not_record_twice(self):
        api = FakeApi(review=[run(6)], jobs={6: [{"id": 62, "name": "claude review"}]})
        api.statuses[6] = ["queued"]
        code, _, _ = self.apply(api, [command(), comment(gate.record(SHA, "KMRH47", RUN_ID))], f"/review-override {SHA}")
        self.assertEqual(code, 0)
        self.assertEqual(api.calls, [["--method", "POST", "repos/o/r/actions/jobs/62/rerun"]])

    def test_the_override_names_the_head_commit_or_is_refused(self):
        for body, reason in [
            (f"/review-override {OTHER}", f"`{OTHER[:7]}` is not the head commit `1f8c4b7`, so its review was not overridden."),
            ("/review-override 1f8c", FULL_SHA_REASON),
            (f"/review-override {SHA[:7]}", FULL_SHA_REASON),
            (f"/review-override {SHA} please", FULL_SHA_REASON),
        ]:
            with self.subTest(body=body):
                api = FakeApi(review=[run(6)])
                code, _, out = self.apply(api, [], body)
                self.assertEqual(code, 1)
                self.assertEqual(api.calls, [self.refusal(reason)])
                self.assertIn(f"::error::{reason}", out)

    def test_only_a_finished_review_can_be_overridden(self):
        for review in [[], [run(6, "in_progress", None)]]:
            with self.subTest(review=review):
                api = FakeApi(review=review)
                code, _, _ = self.apply(api, [])
                self.assertEqual(code, 1)
                self.assertEqual(api.calls, [self.refusal("the review of `1f8c4b7` has not finished, so there is no verdict to override yet.")])

    def test_a_passed_review_needs_no_override(self):
        api = FakeApi(review=[run(6, conclusion="success")])
        code, _, out = self.apply(api, [])
        self.assertEqual(code, 0)
        self.assertIn("the review of 1f8c4b7 already passed", out)
        self.assertEqual(api.calls, [])


class MainTests(unittest.TestCase):
    def test_an_unknown_command_is_a_usage_error(self):
        with mock.patch("sys.stderr", new_callable=io.StringIO) as stderr:
            self.assertEqual(gate.main(["review_gate.py", "rerun-waits"]), 2)
        self.assertIn("usage: review_gate.py verdict|superseded|override", stderr.getvalue())

    def test_a_failed_verdict_lookup_fails_closed(self):
        env = {"GITHUB_REPOSITORY": "o/r", "PR_NUMBER": "7", "HEAD_SHA": SHA, "EVENT": "pull_request", "VERDICT": "conditional", "BASE": "main"}
        for lookup, pull, fetch in [
            ("base", mock.Mock(side_effect=RuntimeError("HTTP 502")), mock.Mock()),
            ("comments", mock.Mock(return_value={"base": {"ref": "main"}}), mock.Mock(side_effect=RuntimeError("HTTP 502"))),
        ]:
            with (
                self.subTest(lookup=lookup),
                mock.patch.dict(gate.os.environ, env),
                mock.patch.object(gate, "gh_json", pull),
                mock.patch.object(gate, "comments", fetch),
            ):
                out = io.StringIO()
                with redirect_stdout(out):
                    self.assertEqual(gate.main(["review_gate.py", "verdict"]), 1)
                self.assertIn("::error::HTTP 502", out.getvalue())


def stream(*events: dict) -> str:
    return "\n".join(json.dumps(event) for event in events) + "\n"


def api_error(kind: str | None, parent: str | None = None) -> dict:
    event = {"type": "assistant", "parent_tool_use_id": parent, "message": {"content": [{"type": "text", "text": "API Error"}]}}
    if kind:
        event["error"] = kind
    return event


class UsageTests(unittest.TestCase):
    def test_a_turn_that_ended_on_a_usage_error_is_usage_exhaustion(self):
        for kind in ["rate_limit", "billing_error"]:
            with self.subTest(kind=kind):
                self.assertTrue(gate.usage_exhausted(stream({"type": "system", "subtype": "init"}, api_error(kind), {"type": "result", "is_error": True})))

    def test_other_review_failures_are_not_usage_exhaustion(self):
        for text in [
            "",
            "not json\n",
            stream(api_error("authentication_failed")),
            stream(api_error("server_error")),
            stream(api_error(None)),
            stream({"type": "result", "is_error": True, "result": "Credit balance is too low"}),
        ]:
            with self.subTest(text=text):
                self.assertFalse(gate.usage_exhausted(text))

    def test_only_the_last_main_thread_message_counts(self):
        self.assertFalse(gate.usage_exhausted(stream(api_error("rate_limit"), api_error(None))))
        self.assertFalse(gate.usage_exhausted(stream(api_error(None), api_error("rate_limit", parent="toolu_1"))))
        self.assertTrue(gate.usage_exhausted(stream(api_error("billing_error"), api_error(None, parent="toolu_1"))))

    def test_a_quoted_usage_message_in_text_is_not_usage_exhaustion(self):
        quoted = {"type": "assistant", "parent_tool_use_id": None, "message": {"content": [{"type": "text", "text": '"error": "rate_limit" Credit balance is too low'}]}}
        self.assertFalse(gate.usage_exhausted(stream(quoted)))

    def test_the_usage_command_reads_the_stream_and_fails_on_a_missing_one(self):
        for text, code in [(stream(api_error("rate_limit")), 0), (stream(api_error(None)), 1)]:
            with tempfile.NamedTemporaryFile("w", delete=False) as handle:
                handle.write(text)
            try:
                self.assertEqual(gate.main(["review_gate.py", "usage", handle.name]), code)
            finally:
                os.unlink(handle.name)
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(gate.main(["review_gate.py", "usage", "/nonexistent/stream.jsonl"]), 1)
        self.assertIn("::error::", out.getvalue())


if __name__ == "__main__":
    unittest.main()
