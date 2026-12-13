import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, it } from "node:test";
import {
	closedForks,
	completeKeyNames,
	effectiveStatus,
	emptyBoard,
	formatActionCounts,
	type ForkRow,
	type InlineTheme,
	isPollutedForkRow,
	MAX_INLINE_FORK_ROWS,
	renderInlineBoardLines,
	rewritePrWatchCommand,
	routePrompt,
	sanitizeBoardState,
	topLevelForks,
	validateKeyName,
	validateSubforkWord,
} from "./board.ts";
import {
	enqueueBoardCommand,
	renderBoardPane,
	stripAnsi,
} from "./board-pane.ts";
import { ForkSupervisor } from "./forks.ts";

const PLAIN_THEME: InlineTheme = {
	fg: (_color: string, text: string) => text,
	bold: (text: string) => text,
};

function sampleFork(overrides: Partial<ForkRow>): ForkRow {
	return {
		id: "pi-1",
		keyName: "alpha",
		friendly: "alpha work",
		project: "/work/app",
		sessionFile: "/tmp/pi-sessions/pi-1.jsonl",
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
			sampleFork({ id: "pi-1", keyName: "idle-one", status: "idle" }),
			sampleFork({ id: "pi-2", keyName: "working-one", status: "working" }),
			sampleFork({ id: "pi-3", keyName: "ask-one", needs: "answer", status: "idle" }),
			sampleFork({ id: "pi-4", keyName: "stopped-one", status: "stopped mid-turn" }),
			sampleFork({
				id: "pi-5",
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
			sampleFork({ id: "pi-1", keyName: "kcd2-next-tasks" }),
			sampleFork({ id: "pi-2", keyName: "undo-testing" }),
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
			sampleFork({ id: "pi-1", keyName: "switchboard-pi" }),
			sampleFork({ id: "pi-2", keyName: "pi-auth" }),
			sampleFork({ id: "pi-3", keyName: "old-one", closed: true }),
		];
		assert.deepEqual(completeKeyNames("pi", forks), ["pi-auth", "switchboard-pi"]);
		const state = emptyBoard();
		state.forks = forks;
		state.closedOrder = ["pi-3"];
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

	it("sanitizes polluted Claude Code records from pi-board.json while keeping valid Pi forks", () => {
		const validPi = sampleFork({
			id: "pi-abcdef123456",
			keyName: "valid-pi-fork",
			sessionFile: "/data/switchboard/pi-sessions/pi-abcdef123456.jsonl",
		});
		const claudeTranscript = sampleFork({
			id: "pi-999999999999",
			keyName: "claude-path",
			sessionFile: "/home/user/.claude/projects/repo/abc.jsonl",
		});
		const hydratedRecord = sampleFork({
			id: "rec-12345678",
			keyName: "hydrated-rec",
			sessionFile: "/data/switchboard/pi-sessions/rec-12345678.jsonl",
		});
		const claudeAgentId = sampleFork({
			id: "a8f3b2c1",
			keyName: "claude-agent",
			sessionFile: "/data/switchboard/pi-sessions/a8f3b2c1.jsonl",
		});

		assert.equal(isPollutedForkRow(validPi), false);
		assert.equal(isPollutedForkRow(claudeTranscript), true);
		assert.equal(isPollutedForkRow(hydratedRecord), true);
		assert.equal(isPollutedForkRow(claudeAgentId), true);

		const { state, removed } = sanitizeBoardState({
			version: 1,
			forks: [validPi, claudeTranscript, hydratedRecord, claudeAgentId],
			closedOrder: ["rec-12345678", "pi-abcdef123456", "a8f3b2c1"],
			newForksAccount: "default",
		});

		assert.equal(removed, 3);
		assert.deepEqual(
			state.forks.map((f) => f.keyName),
			["valid-pi-fork"],
		);
		assert.deepEqual(state.closedOrder, ["pi-abcdef123456"]);
		assert.equal(state.newForksAccount, "default");
	});

	it("starts clean without hydrating historical records and auto-cleans polluted pi-board.json on load", () => {
		const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "pi-sb-test-"));
		try {
			const cleanSupervisor = new ForkSupervisor({
				cliSessions: "/bin/false",
				switchboardDir: tmpDir,
				extensionDir: path.join(tmpDir, "pi-extension"),
				sessionsDir: path.join(tmpDir, "pi-sessions"),
				defaultModel: "deepseek-flash",
				defaultEffort: "medium",
				admittedModels: ["deepseek-flash"],
				projects: [],
			});
			assert.equal(cleanSupervisor.state.forks.length, 0);
			const recovered = cleanSupervisor.recoverFromStartup();
			assert.equal(recovered.broughtBack, 0);
			assert.equal(cleanSupervisor.state.forks.length, 0);

			const boardFile = path.join(tmpDir, "pi-board.json");
			const polluted = {
				version: 1,
				forks: [
					sampleFork({
						id: "pi-111122223333",
						keyName: "real-pi",
						sessionFile: path.join(tmpDir, "pi-sessions", "pi-111122223333.jsonl"),
					}),
					sampleFork({
						id: "rec-deadbeef",
						keyName: "historical-claude-1",
						sessionFile: "/home/user/.claude/projects/foo/1.jsonl",
					}),
					sampleFork({
						id: "claude-uuid-123",
						keyName: "historical-claude-2",
						sessionFile: "/home/user/.claude/projects/foo/2.jsonl",
					}),
				],
				closedOrder: ["rec-deadbeef"],
			};
			fs.writeFileSync(boardFile, JSON.stringify(polluted, null, 2), "utf8");

			const reloaded = new ForkSupervisor({
				cliSessions: "/bin/false",
				switchboardDir: tmpDir,
				extensionDir: path.join(tmpDir, "pi-extension"),
				sessionsDir: path.join(tmpDir, "pi-sessions"),
				defaultModel: "deepseek-flash",
				defaultEffort: "medium",
				admittedModels: ["deepseek-flash"],
				projects: [],
			});
			assert.deepEqual(
				reloaded.state.forks.map((f) => f.keyName),
				["real-pi"],
			);
			const persisted = JSON.parse(fs.readFileSync(boardFile, "utf8")) as { forks: ForkRow[] };
			assert.deepEqual(
				persisted.forks.map((f) => f.keyName),
				["real-pi"],
			);
		} finally {
			fs.rmSync(tmpDir, { recursive: true, force: true });
		}
	});

	it("hides inline widget when 0 forks are open and caps rows when many forks exist", () => {
		const empty = emptyBoard();
		assert.deepEqual(renderInlineBoardLines(empty, undefined, 100, PLAIN_THEME), []);

		const state = emptyBoard();
		for (let i = 1; i <= 10; i++) {
			state.forks.push(
				sampleFork({
					id: `pi-${i}`,
					keyName: `fork-${i}`,
					status: "idle",
					lastActiveMs: 1000 - i,
				}),
			);
		}
		state.forks.push(
			sampleFork({
				id: "pi-closed",
				keyName: "closed-fork",
				closed: true,
				closedAtMs: 500,
			}),
		);

		const lines = renderInlineBoardLines(state, undefined, 100, PLAIN_THEME);
		assert.equal(lines.length, MAX_INLINE_FORK_ROWS + 1);
		assert.ok(lines[0].includes("fork-1"));
		assert.ok(lines[MAX_INLINE_FORK_ROWS - 1].includes(`fork-${MAX_INLINE_FORK_ROWS}`));
		assert.equal(lines[MAX_INLINE_FORK_ROWS], `+${10 - MAX_INLINE_FORK_ROWS} more · 1 closed · ctrl+x tab board`);

		const focusedLines = renderInlineBoardLines(state, "fork-9", 100, PLAIN_THEME);
		assert.ok(focusedLines[0].includes("writing to fork-9"));
		assert.ok(focusedLines.some((line) => line.includes("fork-9") && line.includes("●")));
		assert.ok(focusedLines[focusedLines.length - 1].includes(`+${10 - MAX_INLINE_FORK_ROWS} more`));
	});

	it("renders board-pane empty state with middle status strip and switchboard footer", () => {
		const lines = renderBoardPane(emptyBoard(), {
			width: 72,
			height: 20,
			model: "deepseek-flash",
			effort: "medium",
			selectedIndex: 0,
			showClosed: false,
		});
		assert.equal(lines.length, 20);
		const plain = lines.map(stripAnsi);
		assert.ok(plain[0].includes("SWITCHBOARD"));
		assert.ok(plain.some((l) => l.includes("writing to ● switchboard") && l.includes("idle")));
		assert.ok(plain.some((l) => l.includes("deepseek-flash (medium)") && l.includes("sessions/switchboard")));
		assert.ok(plain.some((l) => l.includes("no open forks")));
		assert.ok(plain[plain.length - 1].includes("switchboard"));
	});

	it("renders board-pane header, page checklist, middle strip, numbered list, PR badges and closed count", () => {
		const pagesDir = fs.mkdtempSync(path.join(os.tmpdir(), "pi-pane-pages-"));
		try {
			fs.writeFileSync(
				path.join(pagesDir, "pi-ask.json"),
				JSON.stringify({
					title: "Live test checklist",
					items: [
						{ id: "1", label: "Check pane split", checked: true },
						{ id: "2", label: "Verify keys", checked: false },
					],
				}),
				"utf8",
			);
			const state = emptyBoard();
			state.writingToKey = "screen-share-poc";
			state.forks = [
				sampleFork({
					id: "pi-ask",
					keyName: "screen-share-poc",
					needs: "answer",
					testNote: "verify layout",
					ask: "Does the right pane align?",
					recommend: "yes",
					doing: "waiting for check",
					workingOn: "match claude split board",
					doneWhen: "all tests pass",
					tokensUsed: 12400,
					prs: [{ number: 716, state: "open", checksFailed: 1 }],
					recentTools: [{ name: "read", summary: "read: board-pane.ts", atMs: 10 }],
					toolCounts: { read: 3, edit: 1 },
				}),
				sampleFork({
					id: "pi-fail",
					keyName: "account-session-friction",
					status: "stopped mid-turn",
					report: "Could not reach worker.",
					tokensUsed: 600,
				}),
				sampleFork({
					id: "pi-work",
					keyName: "switchboard-layout",
					status: "working",
					prs: [{ number: 714, state: "open" }],
				}),
				sampleFork({
					id: "pi-closed",
					keyName: "old-task",
					closed: true,
					closedAtMs: 500,
				}),
			];
			state.closedOrder = ["pi-closed"];

			const lines = renderBoardPane(state, {
				width: 80,
				height: 28,
				model: "deepseek-v4-flash",
				effort: "high",
				selectedIndex: 0,
				showClosed: false,
				pagesDir,
				nowMs: 1000,
			});
			assert.equal(lines.length, 28);
			const plain = lines.map(stripAnsi);
			assert.ok(plain[0].includes("SCREEN-SHARE-POC") && plain[0].includes("NEEDS YOU"));
			assert.ok(plain.some((l) => l.includes("ask: Does the right pane align?")));
			assert.ok(plain.some((l) => l.includes("now waiting for check")));
			assert.ok(plain.some((l) => l.includes("goal match claude split board")));
			assert.ok(plain.some((l) => l.includes("done when all tests pass")));
			assert.ok(plain.some((l) => l.includes("Live test checklist") && l.includes("1 of 2 left")));
			assert.ok(plain.some((l) => l.includes("read: board-pane.ts")));
			assert.ok(plain.some((l) => l.includes("writing to ● screen-share-poc")));
			assert.ok(plain.some((l) => l.includes("deepseek-v4-flash (high)") && l.includes("13.0k tok")));
			assert.ok(plain.some((l) => l.includes("1: ● screen-share-poc") && l.includes("#716") && l.includes("needs you (test)")));
			assert.ok(plain.some((l) => l.includes("2: ● account-session-friction") && l.includes("failed")));
			assert.ok(plain.some((l) => l.includes("3: ● switchboard-layout") && l.includes("#714") && l.includes("working")));
			assert.ok(plain.some((l) => l.includes("1 closed (r shows)")));
			assert.ok(!plain.some((l) => l.includes("old-task")));

			const expanded = renderBoardPane(state, {
				width: 80,
				height: 28,
				model: "deepseek-v4-flash",
				effort: "high",
				selectedIndex: 1,
				showClosed: true,
				pagesDir,
				nowMs: 1000,
			}).map(stripAnsi);
			assert.ok(expanded[0].includes("ACCOUNT-SESSION-FRICTION") && expanded[0].includes("FAILED"));
			assert.ok(expanded.some((l) => l.includes("1 closed (r hides)")));
			assert.ok(expanded.some((l) => l.includes("old-task")));
		} finally {
			fs.rmSync(pagesDir, { recursive: true, force: true });
		}
	});

	it("processes board-pane command queue for focus, interrupt and close", () => {
		const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "pi-sb-cmd-"));
		try {
			const supervisor = new ForkSupervisor({
				cliSessions: "/bin/false",
				switchboardDir: tmpDir,
				extensionDir: path.join(tmpDir, "pi-extension"),
				sessionsDir: path.join(tmpDir, "pi-sessions"),
				defaultModel: "deepseek-flash",
				defaultEffort: "medium",
				admittedModels: ["deepseek-flash"],
				projects: [],
			});
			supervisor.state.forks.push(
				sampleFork({ id: "pi-a", keyName: "alpha", status: "working", unread: true }),
				sampleFork({ id: "pi-b", keyName: "beta", status: "idle" }),
			);
			supervisor.saveBoard();

			enqueueBoardCommand(tmpDir, { action: "focus", keyName: "alpha" });
			assert.equal(supervisor.pollBoardCommands(), true);
			assert.equal(supervisor.writingToKey, "alpha");
			assert.equal(supervisor.state.forks[0].unread, false);
			const saved = JSON.parse(fs.readFileSync(path.join(tmpDir, "pi-board.json"), "utf8")) as {
				writingToKey?: string;
			};
			assert.equal(saved.writingToKey, "alpha");

			enqueueBoardCommand(tmpDir, { action: "interrupt", keyName: "alpha" });
			enqueueBoardCommand(tmpDir, { action: "close", keyName: "beta" });
			assert.equal(supervisor.pollBoardCommands(), true);
			assert.equal(supervisor.state.forks[0].status, "idle");
			assert.equal(supervisor.state.forks[1].closed, true);

			enqueueBoardCommand(tmpDir, { action: "focus" });
			assert.equal(supervisor.pollBoardCommands(), true);
			assert.equal(supervisor.writingToKey, undefined);
		} finally {
			fs.rmSync(tmpDir, { recursive: true, force: true });
		}
	});
});
