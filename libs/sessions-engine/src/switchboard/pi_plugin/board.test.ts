import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
	closedForks,
	completeKeyNames,
	effectiveStatus,
	emptyBoard,
	formatActionCounts,
	type ForkRow,
	rewritePrWatchCommand,
	routePrompt,
	topLevelForks,
	validateKeyName,
	validateSubforkWord,
} from "./board.ts";

function sampleFork(overrides: Partial<ForkRow>): ForkRow {
	return {
		id: "pi-1",
		keyName: "alpha",
		friendly: "alpha work",
		project: "/work/app",
		sessionFile: "/tmp/a.jsonl",
		model: "deepseek-flash",
		effort: "medium",
		needs: "nothing",
		status: "idle",
		unread: false,
		closed: false,
		lastActiveMs: 100,
		tokensUsed: 0,
		prs: [],
		recentTools: [],
		toolCounts: {},
		messages: [],
		watchUrls: [],
		...overrides,
	};
}

describe("Pi switchboard board logic", () => {
	it("validates fork key names and subfork words", () => {
		assert.equal(validateKeyName("switchboard-ui"), null);
		assert.ok(validateKeyName("switchboard"));
		assert.ok(validateKeyName("a".repeat(25)));
		assert.ok(validateKeyName("Bad_Name"));
		assert.equal(validateSubforkWord("tests"), null);
		assert.ok(validateSubforkWord("more-words"));
		assert.ok(validateSubforkWord("toolongword13"));
	});

	it("orders active forks by needs you, stopped mid-turn, working, waiting, then idle", () => {
		const state = emptyBoard();
		state.forks = [
			sampleFork({ id: "1", keyName: "idle-one", status: "idle" }),
			sampleFork({ id: "2", keyName: "working-one", status: "working" }),
			sampleFork({ id: "3", keyName: "ask-one", needs: "answer", status: "idle" }),
			sampleFork({ id: "4", keyName: "stopped-one", status: "stopped mid-turn" }),
			sampleFork({
				id: "5",
				keyName: "watch-one",
				status: "idle",
				watchUrls: ["https://github.com/o/r/pull/9"],
			}),
		];
		assert.deepEqual(
			topLevelForks(state, false).map((r) => [r.keyName, effectiveStatus(r)]),
			[
				["ask-one", "needs you"],
				["stopped-one", "stopped mid-turn"],
				["working-one", "working"],
				["watch-one", "waiting"],
				["idle-one", "idle"],
			],
		);
	});

	it("routes leading-space prompts, colon prefixes, sb commands and active writingTo target", () => {
		const forks = [
			sampleFork({ id: "1", keyName: "kcd2-next-tasks" }),
			sampleFork({ id: "2", keyName: "undo-testing" }),
		];
		assert.deepEqual(routePrompt("orc research foo", "undo-testing", forks), {
			kind: "send",
			keyName: "undo-testing",
			message: "orc research foo",
		});
		assert.deepEqual(routePrompt("orc research foo", undefined, forks), {
			kind: "lead",
			text: "orc research foo",
		});
		assert.deepEqual(routePrompt(" kcd2-next-tasks restart it", undefined, forks), {
			kind: "send",
			keyName: "kcd2-next-tasks",
			message: "restart it",
		});
		assert.deepEqual(routePrompt(" kcd2: yes", undefined, forks), {
			kind: "send",
			keyName: "kcd2-next-tasks",
			message: "yes",
		});
		assert.deepEqual(routePrompt(" testing yes", undefined, forks), {
			kind: "lead",
			text: " testing yes",
		});
		assert.deepEqual(routePrompt(" undo-testing", undefined, forks), {
			kind: "focus",
			keyName: "undo-testing",
		});
		assert.deepEqual(routePrompt(" sb auth list", undefined, forks), {
			kind: "sb",
			args: ["auth", "list"],
		});
	});

	it("completes key names by prefix then later word prefix and tracks closed order", () => {
		const forks = [
			sampleFork({ id: "1", keyName: "switchboard-pi" }),
			sampleFork({ id: "2", keyName: "pi-auth" }),
			sampleFork({ id: "3", keyName: "old-one", closed: true }),
		];
		assert.deepEqual(completeKeyNames("pi", forks), ["pi-auth", "switchboard-pi"]);
		const state = emptyBoard();
		state.forks = forks;
		state.closedOrder = ["3"];
		assert.deepEqual(
			closedForks(state).map((r) => r.keyName),
			["old-one"],
		);
	});

	it("rewrites pr-watch.cjs to fork-watch and summarizes tool counts", () => {
		assert.equal(
			rewritePrWatchCommand(
				"node /x/bin/pr-watch.cjs https://github.com/qol-tools/qol/pull/720 --pretty",
				"pi-abc",
				"/usr/bin/qol-cli-sessions",
			),
			"/usr/bin/qol-cli-sessions fork-watch --agent pi-abc --pr https://github.com/qol-tools/qol/pull/720",
		);
		assert.equal(
			formatActionCounts({ search: 2, read: 4, bash: 1 }),
			"searched 2 patterns, read 4 files, ran 1 command",
		);
	});
});
