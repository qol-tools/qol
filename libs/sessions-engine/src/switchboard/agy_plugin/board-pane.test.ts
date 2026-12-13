import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import {
	type BoardState,
	buildBoardItems,
	computeChecklistProgress,
	handleKey,
	normalizePrTag,
	parseRecordsJson,
	parseSessionsJson,
	readPagesDir,
	renderBoard,
	stripAnsi,
	type StoredPage,
} from "./board-pane.ts";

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
				{
					key: "kcd2-modding",
					friendly: "FOV aim check",
					cwd: "/work/kcd2",
					created_ms: 200,
				},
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

test("readPagesDir and computeChecklistProgress load pages and count remaining checks", () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), "agy-board-pages-"));
	try {
		const stored: StoredPage = {
			page: {
				id: "screen-share-test",
				owner: "screen-share-poc",
				title: "Screen share live test",
				blocks: [
					{
						kind: "kv",
						rows: [{ label: "Build", value: "PR #716" }],
					},
					{
						kind: "checklist",
						items: [
							{ id: "c1", text: "Open picker" },
							{ id: "c2", text: "Select monitor" },
							{ id: "c3", text: "Stop stream" },
						],
					},
				],
			},
			updated_ms: 500,
			answers: [{ id: "c1", verdict: "pass" }],
		};
		fs.writeFileSync(path.join(dir, "screen-share-test.json"), JSON.stringify(stored));
		fs.writeFileSync(path.join(dir, "broken.json"), "{bad");

		const loaded = readPagesDir(dir);
		assert.equal(loaded.length, 1);
		assert.equal(loaded[0].page.owner, "screen-share-poc");
		assert.deepEqual(computeChecklistProgress(loaded[0]), { left: 2, total: 3 });
	} finally {
		fs.rmSync(dir, { recursive: true, force: true });
	}
});

test("buildBoardItems filters switchboard, merges records, attaches pages, and sorts by priority", () => {
	const page: StoredPage = {
		page: {
			id: "screen-share",
			owner: "screen-share-poc",
			title: "Verify portal stream",
			blocks: [
				{
					kind: "checklist",
					items: [
						{ id: "a", text: "Check one" },
						{ id: "b", text: "Check two" },
					],
				},
			],
		},
		answers: [],
	};
	const { open, closed } = buildBoardItems(
		[
			{
				session: "v1:kitty:k1.0:1",
				tool: "agy",
				title: "switchboard",
				cwd: "/sb",
				key: "switchboard",
			},
			{
				session: "v1:kitty:k1.1:2",
				tool: "generic",
				title: "board",
				cwd: "/sb",
			},
			{
				session: "v1:kitty:k1.2:3",
				tool: "codex",
				title: "Working on radio controls",
				cwd: "/work/qol-monorepo",
				key: "radio-controls",
				activity: true,
				prs: ["https://github.com/qol-tools/qol/pull/720"],
			},
			{
				session: "v1:kitty:k1.3:4",
				tool: "claude",
				title: "Screen share",
				cwd: "/work/qol-monorepo",
				key: "screen-share-poc",
				activity: false,
				prs: ["716"],
			},
		],
		[
			{
				key: "screen-share-poc",
				friendly: "duplicate open record",
				cwd: "/work/qol-monorepo",
				created_ms: 300,
			},
			{
				key: "idle-record",
				friendly: "waiting for follow-up",
				cwd: "/work/other",
				created_ms: 200,
			},
			{
				key: "done-record",
				friendly: "all done",
				cwd: "/work/done",
				created_ms: 100,
				done: { at_ms: 150, reason: "Closed by the user." },
			},
		],
		[page],
	);

	assert.equal(open.length, 3);
	assert.equal(open[0].name, "screen-share-poc");
	assert.equal(open[0].status, "needs you");
	assert.deepEqual(open[0].prs, ["#716"]);
	assert.deepEqual(open[0].checklistLeft, { left: 2, total: 2 });

	assert.equal(open[1].name, "radio-controls");
	assert.equal(open[1].status, "working");
	assert.deepEqual(open[1].prs, ["#720"]);

	assert.equal(open[2].name, "idle-record");
	assert.equal(open[2].status, "idle");

	assert.equal(closed.length, 1);
	assert.equal(closed[0].name, "done-record");
	assert.equal(closed[0].closed, true);
});

test("handleKey navigates, jumps, toggles closed, and triggers focus/close/quit", () => {
	const state: BoardState = {
		selected: 0,
		showClosed: false,
		snapshot: {
			open: [
				{
					id: "s1",
					name: "alpha",
					headline: "Alpha work",
					cwd: "/work/a",
					status: "working",
					prs: ["#720"],
					sessionToken: "v1:kitty:k1.1:10",
					closed: false,
				},
				{
					id: "r2",
					name: "beta",
					headline: "Beta record",
					cwd: "/work/b",
					status: "idle",
					prs: [],
					closed: false,
				},
			],
			closed: [
				{
					id: "r3",
					name: "gamma",
					headline: "Gamma done",
					cwd: "/work/c",
					status: "closed",
					prs: [],
					closed: true,
				},
			],
			model: "claude-sonnet-5-5-medium",
			effort: "medium",
			switchboardStatus: "working",
		},
	};

	assert.deepEqual(handleKey(state, "j"), { type: "none" });
	assert.equal(state.selected, 1);

	assert.deepEqual(handleKey(state, "\r"), { type: "none" });

	assert.deepEqual(handleKey(state, "1"), { type: "none" });
	assert.equal(state.selected, 0);

	const focusAction = handleKey(state, "\r");
	assert.equal(focusAction.type, "focus");
	if (focusAction.type === "focus") {
		assert.equal(focusAction.item.name, "alpha");
	}

	const closeAction = handleKey(state, "c");
	assert.equal(closeAction.type, "close");

	assert.deepEqual(handleKey(state, "r"), { type: "none" });
	assert.equal(state.showClosed, true);
	assert.deepEqual(handleKey(state, "3"), { type: "none" });
	assert.equal(state.selected, 2);

	assert.deepEqual(handleKey(state, "r"), { type: "none" });
	assert.equal(state.showClosed, false);
	assert.equal(state.selected, 1);

	assert.deepEqual(handleKey(state, "q"), { type: "quit" });
});

test("renderBoard draws top detail, middle status strip, and bottom numbered list", () => {
	const state: BoardState = {
		selected: 0,
		showClosed: false,
		snapshot: {
			open: [
				{
					id: "s1",
					name: "screen-share-poc",
					headline: "portal backend and picker",
					cwd: "/work/qol-monorepo",
					status: "needs you",
					prs: ["#716"],
					sessionToken: "v1:kitty:k1.1:10",
					tool: "claude",
					closed: false,
					checklistLeft: { left: 2, total: 3 },
					page: {
						page: {
							id: "p1",
							owner: "screen-share-poc",
							title: "Live test screen share",
							blocks: [
								{
									kind: "checklist",
									items: [
										{ id: "c1", text: "Open picker" },
										{ id: "c2", text: "Share window" },
									],
								},
							],
						},
						answers: [{ id: "c1", verdict: "pass" }],
					},
				},
				{
					id: "s2",
					name: "switchboard-layout",
					headline: "split pane layout",
					cwd: "/work/qol-monorepo",
					status: "working",
					prs: ["#714"],
					sessionToken: "v1:kitty:k1.2:20",
					closed: false,
				},
			],
			closed: [
				{
					id: "r3",
					name: "done-item",
					headline: "finished",
					cwd: "/work/qol-monorepo",
					status: "closed",
					prs: [],
					closed: true,
				},
			],
			model: "claude-sonnet-5-5-medium",
			effort: "high",
			switchboardStatus: "working",
		},
	};

	const frame = renderBoard(state, 72, 24);
	const plainLines = frame.split("\n").map(stripAnsi);
	assert.equal(plainLines.length, 24);
	const plain = plainLines.join("\n");

	assert.match(plain, /SCREEN-SHARE-POC/);
	assert.match(plain, /Live test screen share/);
	assert.match(plain, /\[x\] Open picker/);
	assert.match(plain, /\[ \] Share window/);
	assert.match(plain, /writing to ● switchboard/);
	assert.match(plain, /agy working/);
	assert.match(plain, /claude-sonnet-5-5-medium \(high\)\s+sessions\/switchboard/);
	assert.match(plain, /1: ● screen-share-poc 2 of 3 left/);
	assert.match(plain, /#716/);
	assert.match(plain, /2: ● switchboard-layout/);
	assert.match(plain, /#714/);
	assert.match(plain, /1 closed/);
	assert.match(plain, /switchboard ─/);
	assert.equal(normalizePrTag("https://github.com/org/repo/pull/88"), "#88");
});
