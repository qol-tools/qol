import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import {
	buildBoardItems,
	computeChecklistProgress,
	emptyBoard,
	normalizePrTag,
	parseRecordsJson,
	parseSessionsJson,
	parseStateLooks,
	readPagesDir,
	readPrsDir,
	readWatchesDir,
	type StoredPage,
	stripAnsi,
} from "./board.ts";
import { handleKey, type PaneState, renderBoard } from "./board-pane.ts";

test("parseSessionsJson and parseRecordsJson handle valid and invalid input", () => {
	assert.deepEqual(parseSessionsJson("not json"), []);
	assert.deepEqual(parseRecordsJson("{}"), []);

	const sessions = parseSessionsJson(
		JSON.stringify([
			{
				session: "v1:kitty:k1.1:100",
				tool: "codex",
				title: "Fix PR 716",
				cwd: "/work/qol-monorepo",
				key: "fix-pr-716",
				activity: true,
				prs: ["https://github.com/qol-tools/qol/pull/716"],
			},
			{ bad: true },
		]),
	);
	assert.equal(sessions.length, 1);
	assert.equal(sessions[0].key, "fix-pr-716");

	const records = parseRecordsJson(
		JSON.stringify({
			records: [
				{ key: "kcd2-modding", friendly: "FOV aim check", cwd: "/work/kcd2", created_ms: 200 },
				{
					key: "old-task",
					friendly: "finished",
					cwd: "/work/old",
					created_ms: 100,
					done: { at_ms: 150, reason: "Merged." },
				},
			],
		}),
	);
	assert.equal(records.length, 2);
	assert.equal(records[1].done?.reason, "Merged.");
});

test("readPagesDir, readPrsDir, readWatchesDir and computeChecklistProgress use real schemas", () => {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "agy-board-io-"));
	const pagesDir = path.join(root, "pages");
	const prsDir = path.join(root, "prs");
	const watchesDir = path.join(root, "watches");
	fs.mkdirSync(pagesDir);
	fs.mkdirSync(prsDir);
	fs.mkdirSync(watchesDir);
	try {
		const stored: StoredPage = {
			page: {
				id: "screen-share-test",
				owner: "screen-share-poc",
				title: "Screen share live test",
				blocks: [
					{ kind: "kv", rows: [{ label: "Build", value: "PR #716" }] },
					{
						kind: "checklist",
						items: [
							{ id: "c1", text: "Open picker" },
							{ id: "c2", text: "Select monitor" },
							{ id: "c3", text: "Stop stream" },
						],
					},
					{
						kind: "steps",
						items: [
							{ text: "Install build", state: "done" },
							{ text: "Verify output", state: "now" },
						],
					},
				],
			},
			updated_ms: 500,
			answers: [
				{ item: "c1", verdict: "pass" },
				{ item: "c2", verdict: "fail", note: "blank frame" },
			],
		};
		fs.writeFileSync(path.join(pagesDir, "screen-share-test.json"), JSON.stringify(stored));
		fs.writeFileSync(path.join(pagesDir, "broken.json"), "{bad");
		fs.writeFileSync(
			path.join(prsDir, "screen-share-poc.json"),
			JSON.stringify(["https://github.com/qol-tools/qol/pull/716"]),
		);
		fs.writeFileSync(
			path.join(watchesDir, "watch-1-1.json"),
			JSON.stringify({
				id: "watch-1-1",
				agent_id: "screen-share-poc",
				pull_request: "https://github.com/qol-tools/qol/pull/716",
				state: "watching",
			}),
		);

		const loaded = readPagesDir(pagesDir);
		assert.equal(loaded.length, 1);
		assert.deepEqual(computeChecklistProgress(loaded[0]), { left: 1, failed: 1, total: 3 });
		assert.deepEqual(readPrsDir(prsDir), {
			"screen-share-poc": ["https://github.com/qol-tools/qol/pull/716"],
		});
		assert.equal(readWatchesDir(watchesDir).length, 1);
	} finally {
		fs.rmSync(root, { recursive: true, force: true });
	}
});

test("buildBoardItems merges forks, sub-forks, sessions, open pulls, and drops closed forks", () => {
	const board = emptyBoard(1_000);
	board.forks.push(
		{
			conversationId: "11111111-1111-1111-1111-111111111111",
			keyName: "auth-fix",
			friendly: "Fix token refresh",
			project: "/work/qol-monorepo",
			isWorking: false,
			stated: { needs: "answer", ask: "Rotate keys?", recommend: "Yes, rotate now.", test: "Check login", atMs: 900 },
			testNote: "Check login",
			task: { workingOn: "Fix refresh race in PR #720", doneWhen: "CI green", atMs: 800 },
			prs: ["https://github.com/qol-tools/qol/pull/720"],
			actionCounts: { read: 2, edit: 1 },
			startedAtMs: 500,
			updatedAtMs: 900,
		},
		{
			conversationId: "22222222-2222-2222-2222-222222222222",
			keyName: "parent-task",
			friendly: "Umbrella task",
			project: "/work/qol-monorepo",
			isWorking: false,
			prs: [],
			actionCounts: {},
			startedAtMs: 500,
			updatedAtMs: 900,
		},
		{
			conversationId: "33333333-3333-3333-3333-333333333333",
			keyName: "parent-task-docs",
			friendly: "Update docs",
			project: "/work/qol-monorepo",
			parentConversationId: "22222222-2222-2222-2222-222222222222",
			parentKey: "parent-task",
			isWorking: true,
			prs: ["https://github.com/qol-tools/qol/pull/733"],
			actionCounts: {},
			startedAtMs: 600,
			updatedAtMs: 950,
		},
		{
			conversationId: "44444444-4444-4444-4444-444444444444",
			keyName: "closed-fork",
			friendly: "Already done",
			project: "/work/qol-monorepo",
			closed: true,
			isWorking: false,
			prs: [],
			actionCounts: {},
			startedAtMs: 100,
			updatedAtMs: 200,
		},
	);

	const { items, openPulls } = buildBoardItems(
		board,
		[
			{ session: "v1:kitty:k1.0:1", tool: "agy", title: "switchboard", cwd: "/sb", key: "switchboard" },
			{ session: "v1:kitty:k1.1:2", tool: "generic", title: "board", cwd: "/sb" },
			{ session: "v1:kitty:k1.2:3", tool: "codex", title: "Radio", cwd: "/work/qol", key: "radio", activity: false },
		],
		[
			{ key: "done-record", friendly: "finished", cwd: "/work/old", created_ms: 100, done: { at_ms: 150, reason: "done" } },
			{ key: "idle-record", friendly: "parked", cwd: "/work/other", created_ms: 200 },
		],
		[],
		{ "closed-fork": ["https://github.com/qol-tools/qol/pull/799"] },
		[{ id: "watch-1-2", agent_id: "auth-fix", pull_request: "https://github.com/qol-tools/qol/pull/720", state: "watching" }],
	);

	assert.equal(items.some((item) => item.name === "closed-fork"), false);
	assert.equal(items.some((item) => item.name === "done-record"), false);
	assert.equal(items[0].name, "auth-fix");
	assert.equal(items[0].stateLabel, "needs you (test)");
	assert.equal(items[0].needsUser, true);
	assert.equal(items[1].name, "parent-task");
	assert.equal(items[1].stateLabel, "waits on 1");
	assert.equal(items[1].subforks.length, 1);
	assert.equal(items[1].prs[0].number, 733);
	assert.equal(openPulls.length, 1);
	assert.equal(openPulls[0].number, 799);
	assert.equal(openPulls[0].sessionKey, "closed-fork");
});

test("handleKey navigates, toggles idle and pulls, and triggers focus/close/quit", () => {
	const state: PaneState = {
		selected: 0,
		showIdle: false,
		showAllPulls: false,
		snapshot: {
			items: [
				{
					id: "s1",
					name: "alpha",
					friendly: "Alpha work",
					headline: "Alpha work",
					cwd: "/work/a",
					status: "working",
					stateLabel: "working",
					needsUser: false,
					actionCounts: {},
					prs: [],
					sessionToken: "v1:kitty:k1.1:10",
					updatedAtMs: 1000,
					activeSubforks: 0,
					subforks: [],
					isFork: false,
				},
				{
					id: "r2",
					name: "beta",
					friendly: "Beta idle",
					headline: "Beta idle",
					cwd: "/work/b",
					status: "idle",
					stateLabel: "idle",
					needsUser: false,
					actionCounts: {},
					prs: [],
					updatedAtMs: 1000,
					activeSubforks: 0,
					subforks: [],
					isFork: true,
				},
			],
			openPulls: [],
			model: "gemini-4-neon-medium",
			effort: "high",
			account: "default",
			switchboardStatus: "working",
			stateLooks: parseStateLooks('[{"state":"working","color":"green","bold":false}]'),
			nowMs: 5000,
		},
	};

	assert.equal(handleKey(state, "\r").type, "focus");
	assert.equal(handleKey(state, "c").type, "close");
	handleKey(state, "i");
	assert.equal(state.showIdle, true);
	handleKey(state, "2");
	assert.equal(state.selected, 1);
	handleKey(state, "p");
	assert.equal(state.showAllPulls, true);
	assert.equal(handleKey(state, "q").type, "quit");
});

test("renderBoard draws Claude-style rules, asks, sub-forks, pages, open pulls, and idle fold", () => {
	const state: PaneState = {
		selected: 0,
		showIdle: false,
		showAllPulls: false,
		snapshot: {
			items: [
				{
					id: "f1",
					name: "board-parity",
					friendly: "Parity work",
					headline: "Parity wired",
					cwd: "/work/qol-monorepo",
					status: "needs you",
					stateLabel: "needs you (test)",
					needsUser: true,
					ask: "Approve the layout?",
					recommend: "Yes, ship it.",
					testNote: "Check board pane",
					workingOn: "Match Claude switchboard",
					doneWhen: "CI green",
					currentAction: "editing board.ts",
					actionCounts: { read: 2, edit: 1 },
					prs: [{ url: "https://github.com/qol-tools/qol/pull/720", number: 720, repo: "qol-tools/qol", state: "open", watched: true }],
					model: "gemini-4-neon-high",
					tokens: 42_000,
					hasNewReply: true,
					updatedAtMs: 1_000,
					activeSubforks: 1,
					subforks: [
						{
							id: "f2",
							name: "board-parity-tests",
							friendly: "Add tests",
							headline: "Writing tests",
							cwd: "/work/qol-monorepo",
							status: "working",
							stateLabel: "working",
							needsUser: false,
							actionCounts: {},
							prs: [],
							updatedAtMs: 2_000,
							activeSubforks: 0,
							subforks: [],
							isFork: true,
						},
					],
					page: {
						page: {
							id: "p1",
							owner: "board-parity",
							title: "Live test board",
							blocks: [
								{
									kind: "checklist",
									items: [
										{ id: "c1", text: "Open split" },
										{ id: "c2", text: "Toggle idle" },
									],
								},
							],
						},
						answers: [{ item: "c1", verdict: "pass" }],
					},
					checklistLeft: { left: 1, failed: 0, total: 2 },
					isFork: true,
				},
				{
					id: "f3",
					name: "quiet-fork",
					friendly: "Quiet",
					headline: "Done",
					cwd: "/work/qol-monorepo",
					status: "idle",
					stateLabel: "idle",
					needsUser: false,
					actionCounts: {},
					prs: [],
					updatedAtMs: 1_000,
					activeSubforks: 0,
					subforks: [],
					isFork: true,
				},
			],
			openPulls: [
				{
					url: "https://github.com/qol-tools/qol/pull/799",
					number: 799,
					repo: "qol-tools/qol",
					sessionKey: "closed-fork",
					watched: false,
					state: "open",
				},
			],
			model: "gemini-4-neon-medium",
			effort: "high",
			account: "default",
			switchboardStatus: "working",
			stateLooks: parseStateLooks('[{"state":"your turn","color":"yellow","bold":true}]'),
			nowMs: 61_000,
		},
	};

	const frame = renderBoard(state, 80, 28);
	const plainLines = frame.split("\n").map(stripAnsi);
	assert.equal(plainLines.length, 28);
	const plain = plainLines.join("\n");

	assert.match(plain, /BOARD-PARITY ASKS YOU/);
	assert.match(plain, /Approve the layout\?/);
	assert.match(plain, /recommend: Yes, ship it\./);
	assert.match(plain, /YOUR TEST Check board pane/);
	assert.match(plain, /─── writing to  ● board-parity/);
	assert.match(plain, /now editing board\.ts/);
	assert.match(plain, /42k/);
	assert.match(plain, /─── forks  2/);
	assert.match(plain, /└ ● tests/);
	assert.match(plain, /1 idle \(i shows\)/);
	assert.match(plain, /─── open pull requests  1/);
	assert.match(plain, /#799 qol-tools\/qol/);
	assert.match(plain, /new forks on default/);
	assert.equal(normalizePrTag("https://github.com/org/repo/pull/88"), "#88");
});
