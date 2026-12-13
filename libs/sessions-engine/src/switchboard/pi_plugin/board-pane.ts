import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import {
	activeSubforkCount,
	type BoardState,
	childForks,
	closedForks,
	effectiveStatus,
	emptyBoard,
	type ForkPr,
	type ForkRow,
	formatActionCounts,
	formatAge,
	formatTokens,
	sanitizeBoardState,
	topLevelForks,
} from "./board.ts";

export const BOARD_CMD_FILE = "pi-board-cmd.json";
const BOARD_FILE = "pi-board.json";

export interface BoardPaneCommand {
	id: string;
	action: "focus" | "close" | "interrupt";
	keyName?: string;
	force?: boolean;
	atMs: number;
}

export interface BoardPageItem {
	id: string;
	label: string;
	checked?: boolean;
	state?: string;
	note?: string;
}

export interface BoardPageData {
	title?: string;
	summary?: string;
	items?: BoardPageItem[];
	actions?: string[];
}

export interface BoardPaneOptions {
	width: number;
	height: number;
	model: string;
	effort: string;
	selectedIndex: number;
	showClosed: boolean;
	pagesDir?: string;
	nowMs?: number;
	notice?: string;
}

const RESET = "\x1b[0m";
const BOLD = "\x1b[1m";
const DIM = "\x1b[2m";
const FG_RED = "\x1b[38;5;203m";
const FG_GREEN = "\x1b[38;5;78m";
const FG_YELLOW = "\x1b[38;5;214m";
const FG_CYAN = "\x1b[36m";
const FG_BLUE = "\x1b[38;5;75m";
const FG_MUTED = "\x1b[38;5;245m";
const FG_RULE = "\x1b[38;5;238m";
const BG_SELECTED = "\x1b[48;5;236m";

const ANSI_RE = /\x1b\[[0-9;]*[A-Za-z]/g;

export function stripAnsi(text: string): string {
	return text.replace(ANSI_RE, "");
}

function visibleLength(text: string): number {
	return stripAnsi(text).length;
}

function truncateAnsi(text: string, maxWidth: number): string {
	if (maxWidth <= 0) {
		return "";
	}
	if (visibleLength(text) <= maxWidth) {
		return text;
	}
	const target = maxWidth > 1 ? maxWidth - 1 : maxWidth;
	let out = "";
	let seen = 0;
	let i = 0;
	while (i < text.length && seen < target) {
		if (text[i] === "\x1b" && text[i + 1] === "[") {
			const end = text.indexOf("m", i);
			if (end !== -1) {
				out += text.slice(i, end + 1);
				i = end + 1;
				continue;
			}
		}
		out += text[i];
		seen++;
		i++;
	}
	if (maxWidth > 1) {
		out += "…";
	}
	return `${out}${RESET}`;
}

function padRightAnsi(text: string, width: number): string {
	const clipped = truncateAnsi(text, width);
	const len = visibleLength(clipped);
	return len < width ? `${clipped}${" ".repeat(width - len)}` : clipped;
}

function alignLeftRight(left: string, right: string, width: number): string {
	const rightLen = visibleLength(right);
	if (rightLen === 0) {
		return truncateAnsi(left, width);
	}
	if (rightLen >= width) {
		return truncateAnsi(right, width);
	}
	const maxLeft = Math.max(0, width - rightLen - 1);
	const clippedLeft = truncateAnsi(left, maxLeft);
	const gap = Math.max(1, width - visibleLength(clippedLeft) - rightLen);
	return `${clippedLeft}${" ".repeat(gap)}${right}`;
}

function colorDot(row: ForkRow, isWritingTo: boolean): string {
	if (isWritingTo) {
		return `${FG_YELLOW}●${RESET}`;
	}
	const status = effectiveStatus(row);
	if (status === "needs you") {
		return `${FG_YELLOW}●${RESET}`;
	}
	if (status === "stopped mid-turn") {
		return `${FG_RED}●${RESET}`;
	}
	if (status === "working") {
		return `${FG_GREEN}●${RESET}`;
	}
	if (status === "waiting") {
		return `${FG_CYAN}●${RESET}`;
	}
	return `${FG_MUTED}●${RESET}`;
}

function colorPrBadge(pr: ForkPr): string {
	const label = `#${pr.number}`;
	if (pr.state !== "open") {
		return `${FG_MUTED}${label}${RESET}`;
	}
	if (pr.reviewFailed || (pr.checksFailed ?? 0) > 0 || pr.watched === false) {
		return `${FG_RED}${label}${RESET}`;
	}
	if (pr.liveTestNeeded) {
		return `${FG_YELLOW}${label}${RESET}`;
	}
	return `${FG_CYAN}${label}${RESET}`;
}

function colorStateText(row: ForkRow, state: BoardState): string {
	const status = effectiveStatus(row);
	if (status === "needs you") {
		const label = row.testNote ? "needs you (test)" : "needs you";
		return `${FG_YELLOW}${label}${RESET}`;
	}
	if (status === "stopped mid-turn") {
		return `${FG_RED}failed${RESET}`;
	}
	const activeSubs = activeSubforkCount(state, row.id);
	if (status === "working") {
		return `${FG_GREEN}working${RESET}`;
	}
	if (activeSubs > 0) {
		return `${FG_CYAN}waits on ${activeSubs}${RESET}`;
	}
	if (status === "waiting") {
		const prSuffix = row.watchUrls.length > 0 ? ` #${row.watchUrls[0].split("/").pop() ?? ""}` : "";
		return `${FG_CYAN}waiting${prSuffix}${RESET}`;
	}
	return `${FG_MUTED}idle${RESET}`;
}

function overallStatusText(state: BoardState, openRows: ForkRow[]): string {
	if (state.writingToKey) {
		const target = openRows.find((r) => r.keyName === state.writingToKey);
		if (target) {
			return colorStateText(target, state);
		}
	}
	if (openRows.some((r) => effectiveStatus(r) === "needs you")) {
		return `${FG_YELLOW}needs you${RESET}`;
	}
	if (openRows.some((r) => effectiveStatus(r) === "working")) {
		return `${FG_GREEN}working${RESET}`;
	}
	if (openRows.some((r) => effectiveStatus(r) === "stopped mid-turn")) {
		return `${FG_RED}failed${RESET}`;
	}
	if (openRows.some((r) => effectiveStatus(r) === "waiting")) {
		return `${FG_CYAN}waiting${RESET}`;
	}
	return `${FG_MUTED}idle${RESET}`;
}

export function readBoardStateFromDisk(switchboardDir: string): BoardState {
	const boardFile = path.join(switchboardDir, BOARD_FILE);
	if (!fs.existsSync(boardFile)) {
		return emptyBoard();
	}
	try {
		const parsed = JSON.parse(fs.readFileSync(boardFile, "utf8")) as Partial<BoardState>;
		return sanitizeBoardState(parsed).state;
	} catch {
		return emptyBoard();
	}
}

export function readForkPageFromDisk(pagesDir: string | undefined, fork: ForkRow): BoardPageData | null {
	if (!pagesDir) {
		return null;
	}
	for (const candidateName of [`${fork.id}.json`, `${fork.keyName}.json`]) {
		const candidate = path.join(pagesDir, candidateName);
		if (!fs.existsSync(candidate)) {
			continue;
		}
		try {
			return JSON.parse(fs.readFileSync(candidate, "utf8")) as BoardPageData;
		} catch {
			return null;
		}
	}
	return null;
}

export function enqueueBoardCommand(
	switchboardDir: string,
	cmd: Omit<BoardPaneCommand, "id" | "atMs">,
): BoardPaneCommand {
	fs.mkdirSync(switchboardDir, { recursive: true });
	const cmdFile = path.join(switchboardDir, BOARD_CMD_FILE);
	const entry: BoardPaneCommand = {
		...cmd,
		id: `cmd-${crypto.randomBytes(4).toString("hex")}`,
		atMs: Date.now(),
	};
	let queue: BoardPaneCommand[] = [];
	if (fs.existsSync(cmdFile)) {
		try {
			const parsed = JSON.parse(fs.readFileSync(cmdFile, "utf8")) as unknown;
			if (Array.isArray(parsed)) {
				queue = parsed.filter((item): item is BoardPaneCommand => Boolean(item && typeof item === "object"));
			} else if (parsed && typeof parsed === "object") {
				queue = [parsed as BoardPaneCommand];
			}
		} catch {}
	}
	queue.push(entry);
	const tmp = `${cmdFile}.tmp.${process.pid}`;
	fs.writeFileSync(tmp, JSON.stringify(queue, null, 2), "utf8");
	fs.renameSync(tmp, cmdFile);
	return entry;
}

function buildDetailLines(
	state: BoardState,
	selected: ForkRow | undefined,
	opts: BoardPaneOptions,
): string[] {
	const width = opts.width;
	const lines: string[] = [];

	if (!selected) {
		lines.push(truncateAnsi(`${BOLD}SWITCHBOARD${RESET}`, width));
		lines.push(truncateAnsi(`${FG_MUTED}No open forks · ask Pi on the left to start work.${RESET}`, width));
		if (opts.notice) {
			lines.push(truncateAnsi(`${FG_CYAN}${opts.notice}${RESET}`, width));
		}
		lines.push(truncateAnsi(`${FG_MUTED}r closed · q quit${RESET}`, width));
		return lines;
	}

	const status = effectiveStatus(selected);
	const titleSuffix =
		status === "stopped mid-turn"
			? ` ${FG_RED}FAILED${RESET}`
			: status === "needs you"
				? ` ${FG_YELLOW}NEEDS YOU${RESET}`
				: status === "working"
					? ` ${FG_GREEN}WORKING${RESET}`
					: "";
	lines.push(truncateAnsi(`${BOLD}${selected.keyName.toUpperCase()}${RESET}${titleSuffix}`, width));

	if (selected.ask) {
		lines.push(truncateAnsi(`${FG_YELLOW}ask:${RESET} ${selected.ask}`, width));
		if (selected.recommend) {
			lines.push(truncateAnsi(`${FG_MUTED}rec:${RESET} ${selected.recommend}`, width));
		}
	} else if (selected.report) {
		lines.push(truncateAnsi(selected.report, width));
	} else if (selected.friendly) {
		lines.push(truncateAnsi(`${FG_MUTED}${selected.friendly}${RESET}`, width));
	}

	if (selected.doing) {
		lines.push(truncateAnsi(`${FG_MUTED}now${RESET} ${FG_CYAN}${selected.doing}${RESET}`, width));
	}
	if (selected.workingOn) {
		lines.push(truncateAnsi(`${FG_MUTED}goal${RESET} ${selected.workingOn}`, width));
	}
	if (selected.doneWhen) {
		lines.push(truncateAnsi(`${FG_MUTED}done when${RESET} ${selected.doneWhen}`, width));
	}

	const page = readForkPageFromDisk(opts.pagesDir, selected);
	if (page?.title || (page?.items && page.items.length > 0)) {
		const items = page.items ?? [];
		const remaining = items.filter((item) => !item.checked).length;
		const summary =
			items.length > 0 ? ` ${FG_YELLOW}${remaining} of ${items.length} left${RESET}` : "";
		lines.push(truncateAnsi(`${BOLD}${page.title ?? "checklist"}${RESET}${summary}`, width));
		for (const item of items.slice(0, 4)) {
			const box = item.checked ? `${FG_GREEN}[x]${RESET}` : `${FG_MUTED}[ ]${RESET}`;
			lines.push(truncateAnsi(`  ${box} ${item.label}`, width));
		}
	}

	const counts = formatActionCounts(selected.toolCounts);
	if (counts) {
		lines.push(truncateAnsi(`${FG_MUTED}${counts}${RESET}`, width));
	}
	for (const tool of selected.recentTools.slice(-3)) {
		lines.push(truncateAnsi(`${FG_MUTED}  • ${tool.summary}${RESET}`, width));
	}

	if (opts.notice) {
		lines.push(truncateAnsi(`${FG_CYAN}${opts.notice}${RESET}`, width));
	}

	lines.push("");
	lines.push(
		truncateAnsi(
			`${FG_MUTED}↵ focus · c close · x interrupt · r closed · ↑/↓ 1-9 select${RESET}`,
			width,
		),
	);
	return lines;
}

function buildMiddleStrip(
	state: BoardState,
	openRows: ForkRow[],
	opts: BoardPaneOptions,
): string[] {
	const width = opts.width;
	const rule = `${FG_RULE}${"─".repeat(Math.max(1, width))}${RESET}`;
	const targetName = state.writingToKey ?? "switchboard";
	const writingLeft = `${FG_MUTED}writing to${RESET} ${FG_YELLOW}●${RESET} ${BOLD}${targetName}${RESET}`;
	const writingRight = overallStatusText(state, openRows);

	const totalTokens = openRows.reduce((sum, row) => sum + (row.tokensUsed ?? 0), 0);
	const effortBit = opts.effort ? ` ${FG_MUTED}(${opts.effort})${RESET}` : "";
	const modelLeft = `${BOLD}${opts.model || "pi"}${RESET}${effortBit}   ${FG_BLUE}sessions/switchboard${RESET}`;
	const tokensRight = `${FG_YELLOW}${formatTokens(totalTokens)} tok${RESET}`;

	return [
		rule,
		alignLeftRight(writingLeft, writingRight, width),
		alignLeftRight(modelLeft, tokensRight, width),
		rule,
	];
}

function buildForkList(
	state: BoardState,
	openRows: ForkRow[],
	closed: ForkRow[],
	selectedIndex: number,
	opts: BoardPaneOptions,
	maxRows: number,
): string[] {
	const width = opts.width;
	const nowMs = opts.nowMs ?? Date.now();
	const lines: string[] = [];

	if (openRows.length === 0) {
		lines.push(truncateAnsi(`${FG_MUTED}  no open forks${RESET}`, width));
	} else {
		const windowSize = Math.max(1, maxRows);
		let start = 0;
		if (openRows.length > windowSize) {
			start = Math.max(0, Math.min(selectedIndex - Math.floor(windowSize / 2), openRows.length - windowSize));
		}
		const slice = openRows.slice(start, start + windowSize);
		slice.forEach((row, offset) => {
			const absIdx = start + offset;
			const isSelected = absIdx === selectedIndex;
			const isWriting = state.writingToKey === row.keyName;
			const num = absIdx < 9 ? `${absIdx + 1}:` : "·:";
			const dot = colorDot(row, isWriting);
			const keyText = isSelected || isWriting ? `${BOLD}${row.keyName}${RESET}` : row.keyName;
			const subCount = childForks(state, row.id, false).length;
			const subTag = subCount > 0 ? ` ${FG_MUTED}+${subCount}${RESET}` : "";
			const unreadTag = row.unread && !isWriting ? ` ${FG_CYAN}◉${RESET}` : "";
			const testTag = row.testNote ? ` ${FG_YELLOW}test${RESET}` : "";
			const left = `${FG_MUTED}${num}${RESET} ${dot} ${keyText}${subTag}${unreadTag}${testTag}`;

			const prBadges = row.prs.slice(0, 2).map(colorPrBadge).join(" ");
			const stateLabel = colorStateText(row, state);
			const right = prBadges ? `${prBadges}  ${stateLabel}` : stateLabel;

			const rowLine = alignLeftRight(left, right, width);
			if (isSelected) {
				lines.push(`${BG_SELECTED}${padRightAnsi(rowLine, width)}${RESET}`);
			} else {
				lines.push(rowLine);
			}
		});
	}

	if (closed.length > 0) {
		const toggleHint = opts.showClosed ? " (r hides)" : " (r shows)";
		lines.push(truncateAnsi(`${FG_MUTED} ${closed.length} closed${toggleHint}${RESET}`, width));
		if (opts.showClosed) {
			for (const row of closed.slice(0, 6)) {
				const age = formatAge(nowMs - (row.closedAtMs ?? row.lastActiveMs));
				lines.push(
					alignLeftRight(
						`${FG_MUTED}  ○ ${row.keyName}${RESET}`,
						`${FG_MUTED}${age}${RESET}`,
						width,
					),
				);
			}
		}
	}

	const label = " switchboard ─";
	const ruleCount = Math.max(0, width - label.length);
	lines.push(truncateAnsi(`${FG_RULE}${"─".repeat(ruleCount)}${label}${RESET}`, width));

	return lines;
}

export function renderBoardPane(state: BoardState, opts: BoardPaneOptions): string[] {
	const width = Math.max(20, opts.width);
	const height = Math.max(10, opts.height);
	const openRows = topLevelForks(state, false);
	const closed = closedForks(state);
	const clampedSelected =
		openRows.length === 0 ? -1 : Math.max(0, Math.min(opts.selectedIndex, openRows.length - 1));
	const selected = clampedSelected >= 0 ? openRows[clampedSelected] : undefined;

	const middleLines = buildMiddleStrip(state, openRows, { ...opts, width, height });
	const maxListRows = Math.max(3, Math.floor((height - middleLines.length) * 0.55));
	const bottomLines = buildForkList(
		state,
		openRows,
		closed,
		clampedSelected,
		{ ...opts, width, height },
		maxListRows,
	);

	const detailBudget = Math.max(1, height - middleLines.length - bottomLines.length);
	const rawDetail = buildDetailLines(state, selected, { ...opts, width, height });
	const topLines = rawDetail.slice(0, detailBudget);
	while (topLines.length < detailBudget) {
		topLines.push("");
	}

	return [...topLines, ...middleLines, ...bottomLines].slice(0, height);
}

function runInteractive(): void {
	const switchboardDir = process.env.QOL_SWITCHBOARD_DIR ?? process.cwd();
	const pagesDir = process.env.QOL_SWITCHBOARD_PAGES || undefined;
	const model = process.env.QOL_SWITCHBOARD_MODEL ?? "pi";
	const effort = process.env.QOL_SWITCHBOARD_EFFORT ?? "medium";
	const once = process.argv.includes("--once");

	if (once) {
		const state = readBoardStateFromDisk(switchboardDir);
		const width = process.stdout.columns ?? 80;
		const height = process.stdout.rows ?? 30;
		const lines = renderBoardPane(state, {
			width,
			height,
			model,
			effort,
			selectedIndex: 0,
			showClosed: false,
			pagesDir,
		});
		process.stdout.write(`${lines.join("\n")}\n`);
		return;
	}

	let selectedIndex = 0;
	let showClosed = false;
	let notice: string | undefined;
	let noticeTimer: ReturnType<typeof setTimeout> | undefined;
	let cleanedUp = false;
	const watchers: fs.FSWatcher[] = [];

	const setNotice = (msg: string): void => {
		notice = msg;
		if (noticeTimer) {
			clearTimeout(noticeTimer);
		}
		noticeTimer = setTimeout(() => {
			notice = undefined;
			draw();
		}, 2500);
	};

	const draw = (): void => {
		const state = readBoardStateFromDisk(switchboardDir);
		const openRows = topLevelForks(state, false);
		if (openRows.length > 0 && selectedIndex >= openRows.length) {
			selectedIndex = openRows.length - 1;
		}
		if (selectedIndex < 0) {
			selectedIndex = 0;
		}
		const width = process.stdout.columns ?? 80;
		const height = process.stdout.rows ?? 30;
		const lines = renderBoardPane(state, {
			width,
			height,
			model,
			effort,
			selectedIndex,
			showClosed,
			pagesDir,
			notice,
		});
		const frame = `\x1b[H${lines.map((line) => `${line}\x1b[K`).join("\r\n")}\x1b[J`;
		process.stdout.write(frame);
	};

	const cleanup = (): void => {
		if (cleanedUp) {
			return;
		}
		cleanedUp = true;
		clearInterval(pollTimer);
		if (noticeTimer) {
			clearTimeout(noticeTimer);
		}
		for (const watcher of watchers) {
			try {
				watcher.close();
			} catch {}
		}
		if (process.stdin.isTTY) {
			try {
				process.stdin.setRawMode(false);
			} catch {}
		}
		process.stdout.write("\x1b[?25h\x1b[?1049l");
	};

	process.on("exit", cleanup);
	process.on("SIGINT", () => {
		cleanup();
		process.exit(0);
	});
	process.on("SIGTERM", () => {
		cleanup();
		process.exit(0);
	});
	process.on("SIGWINCH", draw);

	process.stdout.write("\x1b[?1049h\x1b[?25l");

	const watchDir = (dir: string | undefined): void => {
		if (!dir || !fs.existsSync(dir)) {
			return;
		}
		try {
			const watcher = fs.watch(dir, () => draw());
			watchers.push(watcher);
		} catch {}
	};
	watchDir(switchboardDir);
	watchDir(pagesDir);

	const pollTimer = setInterval(draw, 500);

	if (process.stdin.isTTY) {
		process.stdin.setRawMode(true);
		process.stdin.resume();
		process.stdin.setEncoding("utf8");
		process.stdin.on("data", (chunk: string) => {
			if (chunk === "\x03" || chunk === "q") {
				cleanup();
				process.exit(0);
			}
			const state = readBoardStateFromDisk(switchboardDir);
			const openRows = topLevelForks(state, false);
			if (chunk === "\x1b[A" || chunk === "k") {
				if (openRows.length > 0) {
					selectedIndex = Math.max(0, selectedIndex - 1);
				}
				draw();
				return;
			}
			if (chunk === "\x1b[B" || chunk === "j") {
				if (openRows.length > 0) {
					selectedIndex = Math.min(openRows.length - 1, selectedIndex + 1);
				}
				draw();
				return;
			}
			if (chunk >= "1" && chunk <= "9") {
				const idx = Number(chunk) - 1;
				if (idx < openRows.length) {
					selectedIndex = idx;
				}
				draw();
				return;
			}
			if (chunk === "r") {
				showClosed = !showClosed;
				draw();
				return;
			}
			const selected = openRows[selectedIndex];
			if (chunk === "\r" || chunk === "\n") {
				if (selected) {
					enqueueBoardCommand(switchboardDir, { action: "focus", keyName: selected.keyName });
					setNotice(`writing to ${selected.keyName}`);
				} else {
					enqueueBoardCommand(switchboardDir, { action: "focus" });
					setNotice("writing to switchboard");
				}
				draw();
				return;
			}
			if (chunk === "c" && selected) {
				enqueueBoardCommand(switchboardDir, { action: "close", keyName: selected.keyName });
				setNotice(`closing ${selected.keyName}`);
				draw();
				return;
			}
			if (chunk === "x" && selected) {
				enqueueBoardCommand(switchboardDir, { action: "interrupt", keyName: selected.keyName });
				setNotice(`interrupted ${selected.keyName}`);
				draw();
			}
		});
	}

	draw();
}

const isMain =
	typeof process.argv[1] === "string" &&
	path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
	runInteractive();
}
