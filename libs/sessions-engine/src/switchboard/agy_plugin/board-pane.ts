import { execFile } from "node:child_process";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import {
	type BoardItem,
	buildBoardItems,
	formatActionCounts,
	formatAge,
	formatHomePath,
	formatTokens,
	type ForkPr,
	loadBoard,
	type OpenPullRow,
	parseRecordsJson,
	parseSessionsJson,
	parseStateLooks,
	readPagesDir,
	readPrsDir,
	readWatchesDir,
	type StateLook,
	stripAnsi,
} from "./board.ts";

const RESET = "\x1b[0m";
const BOLD = "\x1b[1m";
const DIM = "\x1b[2m";
const INVERSE = "\x1b[7m";
const RED = "\x1b[31m";
const GREEN = "\x1b[32m";
const YELLOW = "\x1b[33m";
const BLUE = "\x1b[34m";
const MAGENTA = "\x1b[35m";
const CYAN = "\x1b[36m";
const GRAY = "\x1b[90m";
const ORANGE = "\x1b[38;5;208m";
const PINK = "\x1b[38;5;211m";

const POLL_INTERVAL_MS = 2000;
const COMMAND_TIMEOUT_MS = 3000;
const INLINE_OPEN_PRS_LIMIT = 3;

export interface BoardSnapshot {
	items: BoardItem[];
	openPulls: OpenPullRow[];
	model: string;
	effort: string;
	account: string;
	switchboardStatus: "working" | "idle";
	stateLooks: Map<string, StateLook>;
	notice?: string;
	nowMs: number;
}

export interface PaneState {
	selected: number;
	showIdle: boolean;
	showAllPulls: boolean;
	snapshot: BoardSnapshot;
}

export type KeyAction =
	| { type: "none" }
	| { type: "focus"; item: BoardItem }
	| { type: "close"; item: BoardItem }
	| { type: "quit" };

export function visibleLength(text: string): number {
	return stripAnsi(text).length;
}

export function truncateVisible(text: string, maxWidth: number): string {
	if (maxWidth <= 0) {
		return "";
	}
	if (visibleLength(text) <= maxWidth) {
		return text;
	}
	const ellipsis = maxWidth >= 2 ? "…" : "";
	const limit = Math.max(0, maxWidth - ellipsis.length);
	let out = "";
	let visible = 0;
	let i = 0;
	while (i < text.length && visible < limit) {
		if (text[i] === "\x1b" && text[i + 1] === "[") {
			let j = i + 2;
			while (j < text.length && !/[a-zA-Z]/.test(text[j])) {
				j += 1;
			}
			if (j < text.length) {
				out += text.slice(i, j + 1);
				i = j + 1;
				continue;
			}
		}
		out += text[i];
		visible += 1;
		i += 1;
	}
	return `${out}${ellipsis}${RESET}`;
}

export function padVisible(text: string, width: number): string {
	const clipped = truncateVisible(text, width);
	const gap = width - visibleLength(clipped);
	return gap > 0 ? `${clipped}${" ".repeat(gap)}` : clipped;
}

function ansiForColor(color: string): string {
	switch (color) {
		case "red":
			return RED;
		case "green":
			return GREEN;
		case "yellow":
			return YELLOW;
		case "blue":
			return BLUE;
		case "purple":
			return MAGENTA;
		case "cyan":
			return CYAN;
		case "orange":
			return ORANGE;
		case "pink":
			return PINK;
		default:
			return GRAY;
	}
}

function stateColor(status: BoardItem["status"], looks: Map<string, StateLook>): string {
	const lookKey =
		status === "needs you" || status === "failed"
			? "your turn"
			: status === "waiting"
				? "waiting"
				: status === "working"
					? "working"
					: "";
	const look = lookKey ? looks.get(lookKey) : undefined;
	if (look) {
		return `${look.bold ? BOLD : ""}${ansiForColor(look.color)}`;
	}
	switch (status) {
		case "needs you":
			return `${BOLD}${YELLOW}`;
		case "failed":
		case "stopped":
			return RED;
		case "working":
			return GREEN;
		case "waiting":
			return BLUE;
		case "idle":
			return GRAY;
	}
}

function statusDot(status: BoardItem["status"], looks: Map<string, StateLook>): string {
	return `${stateColor(status, looks)}●${RESET}`;
}

function statusText(item: BoardItem, looks: Map<string, StateLook>): string {
	return `${stateColor(item.status, looks)}${item.stateLabel}${RESET}`;
}

function prBadge(pr: ForkPr): string {
	const label = `#${pr.number}`;
	if (pr.state !== "open") {
		return `${DIM}${label}${RESET}`;
	}
	if (!pr.watched) {
		return `${RED}${label}${RESET}`;
	}
	return `${BLUE}${label}${RESET}`;
}

function isFoldableIdle(item: BoardItem): boolean {
	return (
		item.status === "idle" &&
		!item.hasNewReply &&
		!item.testNote &&
		!(item.checklistLeft && item.checklistLeft.left > 0) &&
		item.prs.every((pr) => pr.state !== "open")
	);
}

export function visibleItems(state: PaneState): BoardItem[] {
	if (state.showIdle) {
		return state.snapshot.items;
	}
	return state.snapshot.items.filter((item) => !isFoldableIdle(item));
}

export function clampSelection(state: PaneState): void {
	const items = visibleItems(state);
	if (items.length === 0) {
		state.selected = 0;
	} else if (state.selected >= items.length) {
		state.selected = items.length - 1;
	} else if (state.selected < 0) {
		state.selected = 0;
	}
}

export function handleKey(state: PaneState, rawKey: string): KeyAction {
	const items = visibleItems(state);
	if (rawKey === "\x03" || rawKey === "q" || rawKey === "Q") {
		return { type: "quit" };
	}
	if (rawKey === "\x1b[A" || rawKey === "k") {
		if (items.length > 0) {
			state.selected = (state.selected - 1 + items.length) % items.length;
		}
		return { type: "none" };
	}
	if (rawKey === "\x1b[B" || rawKey === "j") {
		if (items.length > 0) {
			state.selected = (state.selected + 1) % items.length;
		}
		return { type: "none" };
	}
	if (rawKey >= "1" && rawKey <= "9") {
		const index = Number(rawKey) - 1;
		if (index < items.length) {
			state.selected = index;
		}
		return { type: "none" };
	}
	if (rawKey === "i" || rawKey === "I") {
		state.showIdle = !state.showIdle;
		clampSelection(state);
		return { type: "none" };
	}
	if (rawKey === "p" || rawKey === "P") {
		state.showAllPulls = !state.showAllPulls;
		return { type: "none" };
	}
	if (rawKey === "\r" || rawKey === "\n") {
		const item = items[state.selected];
		if (item?.sessionToken) {
			return { type: "focus", item };
		}
		return { type: "none" };
	}
	if (rawKey === "c" || rawKey === "C") {
		const item = items[state.selected];
		if (item?.sessionToken) {
			return { type: "close", item };
		}
		return { type: "none" };
	}
	return { type: "none" };
}

function joinColumns(left: string, right: string, width: number): string {
	const rightLen = visibleLength(right);
	if (rightLen === 0) {
		return padVisible(left, width);
	}
	const maxLeft = Math.max(0, width - rightLen - 1);
	const clippedLeft = truncateVisible(left, maxLeft);
	const gap = Math.max(1, width - visibleLength(clippedLeft) - rightLen);
	return padVisible(`${clippedLeft}${" ".repeat(gap)}${right}`, width);
}

function renderHeadingRule(width: number, leftLabel: string, rightLabel = ""): string {
	const prefix = `─── ${leftLabel} `;
	const suffix = rightLabel ? ` ${rightLabel}` : "";
	const fillLen = Math.max(1, width - visibleLength(prefix) - visibleLength(suffix));
	return padVisible(`${GRAY}${prefix}${"─".repeat(fillLen)}${RESET}${suffix}`, width);
}

function renderDetailArea(
	item: BoardItem | undefined,
	snapshot: BoardSnapshot,
	width: number,
	height: number,
): string[] {
	const lines: string[] = [];
	const asking = snapshot.items.find((one) => one.needsUser);
	const framed = item ?? asking;

	if (!framed) {
		lines.push(`${BOLD}SWITCHBOARD${RESET}`);
		lines.push(`${DIM}No active forks or sessions.${RESET}`);
		if (snapshot.notice) {
			lines.push(`${YELLOW}${snapshot.notice}${RESET}`);
		}
	} else {
		if (framed.needsUser && framed.ask) {
			const header = framed.status === "failed" ? "BLOCKED" : "ASKS YOU";
			lines.push(`${YELLOW}${BOLD}${framed.name.toUpperCase()} ${header}${RESET}`);
			lines.push(framed.ask);
			if (framed.recommend) {
				lines.push(`${DIM}recommend:${RESET} ${framed.recommend}`);
			}
			lines.push("");
		}
		if (framed.testNote) {
			lines.push(`${YELLOW}${BOLD}YOUR TEST${RESET} ${framed.testNote}`);
		}
		if (framed.workingOn) {
			lines.push(`${DIM}goal:${RESET} ${framed.workingOn}`);
		}
		if (framed.doneWhen) {
			lines.push(`${DIM}done:${RESET} ${framed.doneWhen}`);
		}
		if (framed.page) {
			const page = framed.page.page;
			const answers = new Map((framed.page.answers ?? []).map((ans) => [ans.item, ans]));
			lines.push(`${BOLD}${page.title}${RESET}`);
			for (const block of page.blocks ?? []) {
				if (lines.length >= height - 2) {
					break;
				}
				if (block.kind === "kv" && block.rows) {
					for (const row of block.rows) {
						if (lines.length >= height - 2) {
							break;
						}
						lines.push(`${DIM}${row.label}:${RESET} ${row.value}`);
					}
				} else if (block.kind === "checklist" && block.items) {
					for (const check of block.items) {
						if (lines.length >= height - 2) {
							break;
						}
						const ans = answers.get(check.id ?? "");
						const mark =
							ans?.verdict === "pass"
								? `${GREEN}[x]${RESET}`
								: ans?.verdict === "fail"
									? `${RED}[!]${RESET}`
									: ans?.verdict === "skip"
										? `${DIM}[-]${RESET}`
										: `${YELLOW}[ ]${RESET}`;
						lines.push(`  ${mark} ${check.text}`);
					}
				} else if (block.kind === "steps" && block.items) {
					for (const step of block.items) {
						if (lines.length >= height - 2) {
							break;
						}
						const icon =
							step.state === "done"
								? `${GREEN}✓${RESET}`
								: step.state === "now"
									? `${CYAN}▸${RESET}`
									: `${DIM}○${RESET}`;
						lines.push(`  ${icon} ${step.text}`);
					}
				} else if (block.kind === "callout" && block.text) {
					const toneColor = block.tone === "warn" ? YELLOW : block.tone === "bad" ? RED : CYAN;
					lines.push(`  ${toneColor}${block.text}${RESET}`);
				}
			}
		}
		if (!framed.workingOn && !framed.page && !framed.ask) {
			lines.push(framed.headline);
		}
		if (snapshot.notice) {
			lines.push(`${YELLOW}${snapshot.notice}${RESET}`);
		}
	}

	const hints = item?.sessionToken
		? `${DIM}enter${RESET} ${GRAY}focus · ${RESET}${DIM}c${RESET} ${GRAY}close · ${RESET}${DIM}i${RESET} ${GRAY}idle · ${RESET}${DIM}p${RESET} ${GRAY}prs · ${RESET}${DIM}q${RESET} ${GRAY}quit${RESET}`
		: `${DIM}↑/↓${RESET} ${GRAY}select · ${RESET}${DIM}1-9${RESET} ${GRAY}jump · ${RESET}${DIM}i${RESET} ${GRAY}idle · ${RESET}${DIM}p${RESET} ${GRAY}prs · ${RESET}${DIM}q${RESET} ${GRAY}quit${RESET}`;

	const bodyLimit = Math.max(0, height - 1);
	const trimmed = lines.slice(0, bodyLimit).map((line) => padVisible(line, width));
	while (trimmed.length < bodyLimit) {
		trimmed.push(" ".repeat(width));
	}
	if (height > 0) {
		trimmed.push(padVisible(hints, width));
	}
	return trimmed;
}

function renderStatusStrip(
	selected: BoardItem | undefined,
	snapshot: BoardSnapshot,
	width: number,
): string[] {
	if (selected) {
		const left = `${DIM}writing to${RESET}  ${statusDot(selected.status, snapshot.stateLooks)} ${BOLD}${selected.name}${RESET}`;
		const right = statusText(selected, snapshot.stateLooks);
		const prText = selected.prs
			.map((pr) => {
				const watch = pr.state === "merged" ? "merged" : pr.watched ? "watched" : "unwatched";
				return `${prBadge(pr)} ${DIM}${watch}${RESET}`;
			})
			.join("  ");
		const age = selected.updatedAtMs > 0 ? `${DIM}${formatAge(snapshot.nowMs - selected.updatedAtMs)}${RESET}` : "";
		const lines = [renderHeadingRule(width, left, right)];
		if (prText || age) {
			lines.push(joinColumns(prText, age, width));
		}
		if (selected.currentAction) {
			const counts = formatActionCounts(selected.actionCounts);
			const nowLine = counts
				? `${ORANGE}now${RESET} ${selected.currentAction}  ${DIM}${counts}${RESET}`
				: `${ORANGE}now${RESET} ${selected.currentAction}`;
			lines.push(padVisible(nowLine, width));
		}
		const modelPart = selected.model || snapshot.model;
		const folderPart = formatHomePath(selected.cwd) || "sessions/switchboard";
		const leftTags = `${modelPart}  ${DIM}${snapshot.account}${RESET}  ${CYAN}${folderPart}${RESET}`;
		const rightTags = selected.tokens ? `${DIM}${formatTokens(selected.tokens)}${RESET}` : "";
		lines.push(joinColumns(leftTags, rightTags, width));
		return lines;
	}

	const swColor = snapshot.switchboardStatus === "working" ? GREEN : GRAY;
	const swWord = snapshot.switchboardStatus === "working" ? `${GREEN}working${RESET}` : `${DIM}idle${RESET}`;
	const left = `${DIM}writing to${RESET}  ${swColor}●${RESET} ${BOLD}switchboard${RESET}`;
	const modelLabel = snapshot.effort
		? `${snapshot.model} ${DIM}(${snapshot.effort})${RESET}`
		: snapshot.model;
	return [
		renderHeadingRule(width, left, `${DIM}agy${RESET} ${swWord}`),
		joinColumns(
			`${modelLabel}  ${DIM}${snapshot.account}${RESET}  ${CYAN}sessions/switchboard${RESET}`,
			"",
			width,
		),
	];
}

function renderListArea(state: PaneState, width: number, maxRows: number): string[] {
	const items = visibleItems(state);
	const hiddenIdle = state.snapshot.items.length - items.length;
	const lines: string[] = [
		renderHeadingRule(width, `forks  ${state.snapshot.items.length}`),
	];
	const footerReserve = 1 + (state.snapshot.openPulls.length > 0 ? 2 : 0);
	const rowBudget = Math.max(0, maxRows - lines.length - footerReserve);
	let used = 0;

	for (let idx = 0; idx < items.length && used < rowBudget; idx += 1) {
		const item = items[idx];
		const selected = idx === state.selected;
		const num = `${idx + 1}:`;
		const prefix = selected ? `${BOLD}${INVERSE}${num}${RESET}` : `${DIM}${num}${RESET}`;
		const unread = item.hasNewReply ? `${BLUE}◉${RESET} ` : "";
		const nameText = selected ? `${BOLD}${item.name}${RESET}` : item.name;
		const subCount = item.subforks.length > 0 ? ` ${DIM}+${item.subforks.length}${RESET}` : "";
		const testBit =
			item.checklistLeft && item.checklistLeft.left > 0
				? ` ${YELLOW}${item.checklistLeft.left} of ${item.checklistLeft.total} left${RESET}`
				: item.testNote && item.status !== "needs you"
					? ` ${YELLOW}test${RESET}`
					: "";
		const left = `${prefix} ${unread}${statusDot(item.status, state.snapshot.stateLooks)} ${nameText}${subCount}${testBit}`;
		const prBit =
			item.prs.length > 0 ? `${item.prs.map(prBadge).join(" ")}  ` : "";
		const right = `${prBit}${statusText(item, state.snapshot.stateLooks)}`;
		lines.push(joinColumns(left, right, width));
		used += 1;

		for (const sub of item.subforks) {
			if (used >= rowBudget) {
				break;
			}
			const subWord = sub.name.startsWith(`${item.name}-`)
				? sub.name.slice(item.name.length + 1)
				: sub.name;
			lines.push(
				joinColumns(
					`  ${DIM}└${RESET} ${statusDot(sub.status, state.snapshot.stateLooks)} ${subWord}`,
					statusText(sub, state.snapshot.stateLooks),
					width,
				),
			);
			used += 1;
		}
	}

	if (items.length === 0 && hiddenIdle === 0 && used < rowBudget) {
		lines.push(padVisible(`${DIM}no active forks${RESET}`, width));
		used += 1;
	}
	if (hiddenIdle > 0 && used < rowBudget) {
		lines.push(padVisible(`${DIM}${hiddenIdle} idle (i shows)${RESET}`, width));
	}

	if (state.snapshot.openPulls.length > 0) {
		const unwatched = state.snapshot.openPulls.filter((pr) => !pr.watched).length;
		const summary = unwatched > 0 ? `${RED}${unwatched} unwatched${RESET}` : "";
		lines.push(
			renderHeadingRule(
				width,
				`open pull requests  ${state.snapshot.openPulls.length}`,
				summary,
			),
		);
		const shown = state.showAllPulls
			? state.snapshot.openPulls
			: state.snapshot.openPulls.slice(0, INLINE_OPEN_PRS_LIMIT);
		for (const pr of shown) {
			const numColor = pr.watched ? BLUE : RED;
			const prState = pr.watched ? `${BLUE}watched${RESET}` : `${RED}unwatched${RESET}`;
			lines.push(
				joinColumns(
					`${numColor}#${pr.number}${RESET} ${DIM}${pr.repo}${RESET}`,
					`${DIM}${pr.sessionKey}${RESET}  ${prState}`,
					width,
				),
			);
		}
		if (!state.showAllPulls && state.snapshot.openPulls.length > INLINE_OPEN_PRS_LIMIT) {
			const extra = state.snapshot.openPulls.length - INLINE_OPEN_PRS_LIMIT;
			lines.push(padVisible(`${DIM}p: ${extra} more open pull requests${RESET}`, width));
		}
	}

	lines.push(padVisible(`${DIM}new forks on ${state.snapshot.account}${RESET}`, width));
	return lines;
}

export function renderBoard(state: PaneState, cols: number, rows: number): string {
	const width = Math.max(24, cols);
	const height = Math.max(12, rows);
	clampSelection(state);

	const items = visibleItems(state);
	const selectedItem = items[state.selected];
	const statusLines = renderStatusStrip(selectedItem, state.snapshot, width);
	const listReserve = Math.min(
		Math.max(items.length, 1) + 4 + (state.snapshot.openPulls.length > 0 ? 3 : 0),
		Math.max(5, Math.floor(height * 0.5)),
	);
	const detailHeight = Math.max(4, height - statusLines.length - listReserve);
	const actualListHeight = Math.max(3, height - statusLines.length - detailHeight);

	const detailLines = renderDetailArea(selectedItem, state.snapshot, width, detailHeight);
	const listLines = renderListArea(state, width, actualListHeight);

	const frame = [...detailLines, ...statusLines, ...listLines];
	while (frame.length < height) {
		frame.push(" ".repeat(width));
	}
	return frame.slice(0, height).join("\n");
}

function runCommand(program: string, args: string[]): Promise<string | null> {
	return new Promise((resolve) => {
		execFile(
			program,
			args,
			{ encoding: "utf8", timeout: COMMAND_TIMEOUT_MS, maxBuffer: 2 * 1024 * 1024 },
			(error, stdout) => {
				if (error) {
					resolve(null);
					return;
				}
				resolve(stdout);
			},
		);
	});
}

function defaultSwitchboardDir(): string {
	if (process.env.QOL_SWITCHBOARD_DIR?.trim()) {
		return process.env.QOL_SWITCHBOARD_DIR.trim();
	}
	return path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
}

async function pollSnapshot(): Promise<BoardSnapshot> {
	const cli = process.env.QOL_CLI_SESSIONS || "qol";
	const switchboardDir = defaultSwitchboardDir();
	const [sessionsOut, recordsOut] = await Promise.all([
		runCommand(cli, ["sessions", "list", "--json"]),
		runCommand(cli, ["sessions", "record", "list"]),
	]);
	const board = loadBoard(switchboardDir);
	const sessions = sessionsOut ? parseSessionsJson(sessionsOut) : [];
	const records = recordsOut ? parseRecordsJson(recordsOut) : [];
	const pages = readPagesDir(process.env.QOL_SWITCHBOARD_PAGES);
	const linkedPrs = readPrsDir(process.env.QOL_SWITCHBOARD_PRS);
	const watches = readWatchesDir(process.env.QOL_SWITCHBOARD_WATCHES);
	const { items, openPulls } = buildBoardItems(board, sessions, records, pages, linkedPrs, watches);
	const switchboardStatus = items.some((item) => item.status === "working") ? "working" : "idle";
	return {
		items,
		openPulls,
		model: process.env.QOL_SWITCHBOARD_MODEL || "agy",
		effort: process.env.QOL_SWITCHBOARD_EFFORT || "medium",
		account: board.newForksAccount || "default",
		switchboardStatus,
		stateLooks: parseStateLooks(process.env.QOL_SWITCHBOARD_STATE_LOOKS),
		nowMs: Date.now(),
	};
}

async function main(): Promise<void> {
	const once = process.argv.includes("--once");
	const state: PaneState = {
		selected: 0,
		showIdle: true,
		showAllPulls: false,
		snapshot: await pollSnapshot(),
	};

	const cols = process.stdout.columns || 80;
	const rows = process.stdout.rows || 28;

	if (once) {
		process.stdout.write(`${renderBoard(state, cols, rows)}\n`);
		return;
	}

	let cleaned = false;
	const cleanup = (): void => {
		if (cleaned) {
			return;
		}
		cleaned = true;
		if (process.stdin.isTTY) {
			try {
				process.stdin.setRawMode(false);
			} catch {}
		}
		process.stdout.write("\x1b[?25h\x1b[?1049l");
	};

	const draw = (): void => {
		const w = process.stdout.columns || 80;
		const h = process.stdout.rows || 28;
		process.stdout.write(`\x1b[H${renderBoard(state, w, h)}`);
	};

	process.stdout.write("\x1b[?1049h\x1b[?25l");
	draw();

	const timer = setInterval(async () => {
		state.snapshot = await pollSnapshot();
		clampSelection(state);
		draw();
	}, POLL_INTERVAL_MS);

	const shutdown = (): void => {
		clearInterval(timer);
		cleanup();
		process.exit(0);
	};

	process.on("SIGINT", shutdown);
	process.on("SIGTERM", shutdown);
	process.on("SIGWINCH", draw);

	if (process.stdin.isTTY) {
		process.stdin.setRawMode(true);
		process.stdin.resume();
		process.stdin.setEncoding("utf8");
		process.stdin.on("data", async (chunk: string) => {
			const action = handleKey(state, chunk);
			if (action.type === "quit") {
				shutdown();
				return;
			}
			const cli = process.env.QOL_CLI_SESSIONS || "qol";
			if (action.type === "focus" && action.item.sessionToken) {
				const out = await runCommand(cli, ["sessions", "focus", action.item.sessionToken]);
				state.snapshot.notice =
					out === null
						? `failed to focus ${action.item.name}`
						: `focused ${action.item.name}`;
				draw();
				return;
			}
			if (action.type === "close" && action.item.sessionToken) {
				const out = await runCommand(cli, ["sessions", "close", action.item.sessionToken]);
				state.snapshot = await pollSnapshot();
				state.snapshot.notice =
					out === null
						? `failed to close ${action.item.name}`
						: `closed ${action.item.name}`;
				clampSelection(state);
				draw();
				return;
			}
			draw();
		});
	}
}

const isMain =
	typeof process.argv[1] === "string" &&
	path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isMain) {
	main().catch((error) => {
		process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
		process.exit(1);
	});
}
