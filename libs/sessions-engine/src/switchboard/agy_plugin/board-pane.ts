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
	type OpenPullKind,
	type OpenPullRow,
	parseGhOpenPulls,
	parseRecordsJson,
	parseSessionsJson,
	parseStateLooks,
	readPagesDir,
	readPrsDir,
	readWatchesDir,
	reposFromPulls,
	type StateLook,
	stripAnsi,
	updateBoard,
} from "./board.ts";

const RESET = "\x1b[0m";
const BOLD = "\x1b[1m";
const DIM = "\x1b[2m";
const INVERSE = "\x1b[7m";
const FG_RED = "\x1b[38;2;248;113;113m";
const FG_GREEN = "\x1b[38;2;74;222;128m";
const FG_YELLOW = "\x1b[38;2;250;204;21m";
const FG_BLUE = "\x1b[38;2;96;165;250m";
const FG_MAGENTA = "\x1b[38;2;192;132;252m";
const FG_CYAN = "\x1b[38;2;34;211;238m";
const FG_GRAY = "\x1b[38;2;156;163;175m";
const FG_FAINT = "\x1b[38;2;122;122;122m";
const FG_ORANGE = "\x1b[38;2;217;119;87m";
const FG_PINK = "\x1b[38;2;244;114;182m";
const FG_WHITE = "\x1b[38;2;232;234;237m";

const BG_TARGET = "\x1b[48;2;26;27;32m";
const BG_FORK = "\x1b[48;2;47;50;61m";
const BG_GOAL = "\x1b[48;2;70;53;47m";

const POLL_INTERVAL_MS = 2000;
const GH_REFRESH_MS = 60_000;
const COMMAND_TIMEOUT_MS = 4000;
const GH_TIMEOUT_MS = 6000;
const PULLS_INLINE = 3;
const PULLS_TEXT = 12;
const STATE_TEXT = 18;
const COLUMN_GAP = 2;
const NAME_MIN = 12;
const PULL_LEAD = "   ";
const PULL_CELL = 26;
const QUEUED_PULLS_QUERY =
	"query($owner:String!,$name:String!){repository(owner:$owner,name:$name){pullRequests(states:OPEN,first:100){nodes{number isInMergeQueue}}}}";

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
	checkCursor: number;
	notingItemId?: string;
	noteDraft: string;
	showIdle: boolean;
	showAllPulls: boolean;
	snapshot: BoardSnapshot;
}

export type KeyAction =
	| { type: "none" }
	| { type: "focus"; item: BoardItem }
	| { type: "close"; item: BoardItem }
	| { type: "approveAsk"; item: BoardItem }
	| { type: "judge"; pageId: string; itemId: string; verdict: "pass" | "skip" | "fail"; note?: string }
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

function paintBand(text: string, width: number, bg: string): string {
	const clipped = truncateVisible(text, width);
	const gap = Math.max(0, width - visibleLength(clipped));
	const restored = clipped.replaceAll(RESET, `${RESET}${bg}`);
	return `${bg}${restored}${" ".repeat(gap)}${RESET}`;
}

export function padVisible(text: string, width: number): string {
	const clipped = truncateVisible(text, width);
	const gap = width - visibleLength(clipped);
	return gap > 0 ? `${clipped}${" ".repeat(gap)}` : clipped;
}

export function rowWidths(
	bodyColumns: number,
	accountText: number,
): { name: number; account: number; pulls: number; state: number } {
	const account = accountText === 0 ? 0 : accountText + COLUMN_GAP;
	const pulls = PULLS_TEXT + COLUMN_GAP;
	return {
		name: Math.max(NAME_MIN, bodyColumns - account - pulls - STATE_TEXT),
		account,
		pulls,
		state: STATE_TEXT,
	};
}

function fgForColor(color: string): string {
	switch (color) {
		case "red":
			return FG_RED;
		case "green":
			return FG_GREEN;
		case "yellow":
			return FG_YELLOW;
		case "blue":
			return FG_BLUE;
		case "purple":
			return FG_MAGENTA;
		case "cyan":
			return FG_CYAN;
		case "orange":
			return FG_ORANGE;
		case "pink":
			return FG_PINK;
		default:
			return FG_GRAY;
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
		return `${look.bold ? BOLD : ""}${fgForColor(look.color)}`;
	}
	switch (status) {
		case "needs you":
			return `${BOLD}${FG_YELLOW}`;
		case "failed":
		case "stopped":
			return FG_RED;
		case "working":
			return FG_GREEN;
		case "waiting":
			return FG_BLUE;
		case "idle":
			return FG_FAINT;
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
		return `${FG_RED}${label}${RESET}`;
	}
	return `${FG_BLUE}${label}${RESET}`;
}

function pullKindTone(kind: OpenPullKind): string {
	if (kind === "failing") {
		return FG_RED;
	}
	if (kind === "merging") {
		return FG_CYAN;
	}
	if (kind === "draft") {
		return FG_YELLOW;
	}
	return FG_FAINT;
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

function checksOf(item: BoardItem | undefined): Array<{ id: string; text: string; detail?: string }> {
	if (!item?.page?.page.blocks) {
		return [];
	}
	const out: Array<{ id: string; text: string; detail?: string }> = [];
	for (const block of item.page.page.blocks) {
		if (block.kind === "checklist" && Array.isArray(block.items)) {
			for (const check of block.items) {
				if (check.id) {
					out.push({ id: check.id, text: check.text, detail: check.detail });
				}
			}
		}
	}
	return out;
}

export function handleKey(state: PaneState, rawKey: string): KeyAction {
	if (state.notingItemId) {
		if (rawKey === "\x1b") {
			state.notingItemId = undefined;
			state.noteDraft = "";
			return { type: "none" };
		}
		if (rawKey === "\r" || rawKey === "\n") {
			const selected = visibleItems(state)[state.selected];
			const pageId = selected?.page?.page.id;
			const itemId = state.notingItemId;
			const note = state.noteDraft.trim();
			state.notingItemId = undefined;
			state.noteDraft = "";
			if (pageId) {
				return { type: "judge", pageId, itemId, verdict: "fail", note };
			}
			return { type: "none" };
		}
		if (rawKey === "\x7f" || rawKey === "\b") {
			state.noteDraft = state.noteDraft.slice(0, -1);
			return { type: "none" };
		}
		if (rawKey.length === 1 && rawKey >= " ") {
			state.noteDraft += rawKey;
		}
		return { type: "none" };
	}

	const items = visibleItems(state);
	const selected = items[state.selected];
	const pageChecks = checksOf(selected);

	if (rawKey === "\x03" || rawKey === "q" || rawKey === "Q") {
		return { type: "quit" };
	}
	if (rawKey === "\x1b[A" || rawKey === "k") {
		if (items.length > 0) {
			state.selected = (state.selected - 1 + items.length) % items.length;
			state.checkCursor = 0;
		}
		return { type: "none" };
	}
	if (rawKey === "\x1b[B" || rawKey === "j") {
		if (items.length > 0) {
			state.selected = (state.selected + 1) % items.length;
			state.checkCursor = 0;
		}
		return { type: "none" };
	}
	if (rawKey === "\t" && pageChecks.length > 0) {
		state.checkCursor = (state.checkCursor + 1) % pageChecks.length;
		return { type: "none" };
	}
	if (rawKey >= "1" && rawKey <= "9") {
		const index = Number(rawKey) - 1;
		if (index < items.length) {
			state.selected = index;
			state.checkCursor = 0;
		}
		return { type: "none" };
	}
	if ((rawKey === "p" || rawKey === "P") && selected?.page && pageChecks.length > 0) {
		const check = pageChecks[Math.min(state.checkCursor, pageChecks.length - 1)];
		if (check) {
			state.checkCursor = Math.min(state.checkCursor + 1, pageChecks.length - 1);
			return { type: "judge", pageId: selected.page.page.id, itemId: check.id, verdict: "pass" };
		}
	}
	if ((rawKey === "s" || rawKey === "S") && selected?.page && pageChecks.length > 0) {
		const check = pageChecks[Math.min(state.checkCursor, pageChecks.length - 1)];
		if (check) {
			state.checkCursor = Math.min(state.checkCursor + 1, pageChecks.length - 1);
			return { type: "judge", pageId: selected.page.page.id, itemId: check.id, verdict: "skip" };
		}
	}
	if ((rawKey === "f" || rawKey === "F") && selected?.page && pageChecks.length > 0) {
		const check = pageChecks[Math.min(state.checkCursor, pageChecks.length - 1)];
		if (check) {
			state.notingItemId = check.id;
			state.noteDraft = "";
			return { type: "none" };
		}
	}
	if (rawKey === "y" || rawKey === "Y") {
		const firstAsk = state.snapshot.items.find((one) => one.needsUser && one.recommend);
		if (firstAsk) {
			return { type: "approveAsk", item: firstAsk };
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
		if (selected?.sessionToken) {
			return { type: "focus", item: selected };
		}
		return { type: "none" };
	}
	if (rawKey === "c" || rawKey === "C") {
		if (selected?.sessionToken) {
			return { type: "close", item: selected };
		}
		return { type: "none" };
	}
	return { type: "none" };
}

function joinColumns(left: string, right: string, width: number, bg = ""): string {
	const rightLen = visibleLength(right);
	if (rightLen === 0) {
		return bg ? paintBand(left, width, bg) : padVisible(left, width);
	}
	const maxLeft = Math.max(0, width - rightLen - 1);
	const clippedLeft = truncateVisible(left, maxLeft);
	const gap = Math.max(1, width - visibleLength(clippedLeft) - rightLen);
	const joined = `${clippedLeft}${" ".repeat(gap)}${right}`;
	return bg ? paintBand(joined, width, bg) : padVisible(joined, width);
}

function renderTitledRule(
	width: number,
	leftLabel: string,
	rightLabel = "",
	bg = BG_FORK,
): string {
	const left = `${FG_FAINT}─── ${RESET}${leftLabel}`;
	const right = rightLabel ? ` ${rightLabel} ` : "";
	const fillLen = Math.max(1, width - visibleLength(left) - visibleLength(right) - 1);
	const line = `${left}${FG_FAINT} ${"─".repeat(fillLen)}${RESET}${right}`;
	return paintBand(line, width, bg);
}

function wrapText(text: string, width: number): string[] {
	const clean = text.trim();
	if (!clean) {
		return [""];
	}
	const limit = Math.max(12, width);
	const lines: string[] = [];
	const words = clean.split(/\s+/);
	let current = "";
	for (const word of words) {
		if (!current) {
			current = word;
		} else if (current.length + 1 + word.length <= limit) {
			current += ` ${word}`;
		} else {
			lines.push(current);
			current = word;
		}
	}
	if (current) {
		lines.push(current);
	}
	return lines;
}

function renderUpperArea(
	selected: BoardItem | undefined,
	state: PaneState,
	width: number,
	maxHeight: number,
): string[] {
	const lines: string[] = [];
	const { snapshot } = state;
	const waitingOn = snapshot.items.find((one) => one.needsUser);
	const framed = selected ?? waitingOn;

	if (framed && (framed.workingOn || framed.doneWhen)) {
		lines.push(paintBand(`${BOLD}${FG_ORANGE}Goal${RESET}`, width, BG_GOAL));
		for (const line of wrapText(framed.workingOn ?? "—", width - 2)) {
			lines.push(paintBand(`${FG_WHITE}${line}${RESET}`, width, BG_GOAL));
		}
		lines.push(paintBand("", width, BG_GOAL));
		lines.push(paintBand(`${BOLD}${FG_ORANGE}Done when${RESET}`, width, BG_GOAL));
		for (const line of wrapText(framed.doneWhen ?? "—", width - 2)) {
			lines.push(paintBand(`${FG_WHITE}${line}${RESET}`, width, BG_GOAL));
		}
		lines.push(" ".repeat(width));
	}

	if (framed?.page) {
		const page = framed.page.page;
		const answers = new Map((framed.page.answers ?? []).map((ans) => [ans.item, ans]));
		const checks = checksOf(framed);
		const passed = [...answers.values()].filter((a) => a.verdict === "pass").length;
		const failed = [...answers.values()].filter((a) => a.verdict === "fail").length;
		const left = checks.length - passed - failed;
		lines.push(
			joinColumns(
				`${BOLD}${FG_WHITE}${page.title.toUpperCase()}${RESET}`,
				`${FG_FAINT}${passed} pass · ${failed} fail · ${left} left${RESET}`,
				width,
			),
		);
		let checkIndex = 0;
		for (const block of page.blocks ?? []) {
			if (lines.length >= maxHeight - 2) {
				break;
			}
			if (block.kind === "kv" && block.rows) {
				for (const row of block.rows) {
					lines.push(padVisible(`${FG_FAINT}${row.label.padEnd(10)}${RESET} ${FG_WHITE}${row.value}${RESET}`, width));
				}
			} else if (block.kind === "checklist" && block.items) {
				for (const check of block.items) {
					const ans = answers.get(check.id ?? "");
					const isPicked = checkIndex === state.checkCursor;
					const bg = isPicked ? BG_TARGET : "";
					const icon =
						ans?.verdict === "pass"
							? `${FG_GREEN}✓${RESET}`
							: ans?.verdict === "fail"
								? `${FG_RED}✗${RESET}`
								: ans?.verdict === "skip"
									? `${FG_FAINT}–${RESET}`
									: `${FG_YELLOW}○${RESET}`;
					const label =
						ans?.verdict === "pass"
							? `${FG_GREEN}pass${RESET}`
							: ans?.verdict === "fail"
								? `${FG_RED}fail${RESET}`
								: ans?.verdict === "skip"
									? `${FG_FAINT}skip${RESET}`
									: `${FG_FAINT}left${RESET}`;
					const name = isPicked ? `${BOLD}${FG_WHITE}${check.text}${RESET}` : `${FG_WHITE}${check.text}${RESET}`;
					lines.push(joinColumns(`${icon} ${name}`, label, width, bg));
					if (state.notingItemId === check.id) {
						lines.push(paintBand(`  ${FG_ORANGE}note ›${RESET} ${FG_WHITE}${state.noteDraft}█${RESET}`, width, BG_TARGET));
					} else if (ans?.note) {
						lines.push(padVisible(`  ${FG_RED}note${RESET} ${FG_WHITE}${ans.note}${RESET}`, width));
					}
					checkIndex += 1;
				}
			} else if (block.kind === "steps" && block.items) {
				for (const step of block.items) {
					const icon =
						step.state === "done"
							? `${FG_GREEN}✓${RESET}`
							: step.state === "now"
								? `${BOLD}${FG_ORANGE}▸${RESET}`
								: `${FG_FAINT}○${RESET}`;
					lines.push(padVisible(`${icon} ${step.state === "done" ? FG_FAINT : FG_WHITE}${step.text}${RESET}`, width));
				}
			} else if (block.kind === "callout" && block.text) {
				const tone = block.tone === "warn" ? FG_YELLOW : block.tone === "bad" ? FG_RED : FG_CYAN;
				lines.push(padVisible(`${tone}${block.text}${RESET}`, width));
			}
		}
		if (checks.length > 0 && !state.notingItemId) {
			lines.push(padVisible(`${FG_FAINT}tab check · p pass · f fail with a note · s skip${RESET}`, width));
		}
	} else if (framed?.needsUser && framed.ask) {
		const header = framed.status === "failed" ? "BLOCKED" : "ASKS YOU";
		lines.push(padVisible(`${BOLD}${FG_YELLOW}${framed.name.toUpperCase()} ${header}${RESET}`, width));
		for (const line of wrapText(framed.ask, width - 2)) {
			lines.push(padVisible(`${FG_WHITE}${line}${RESET}`, width));
		}
		if (framed.recommend) {
			lines.push(padVisible(`${FG_FAINT}y sends:${RESET} ${FG_GREEN}${framed.recommend}${RESET}`, width));
		}
	} else if (framed?.testNote) {
		lines.push(padVisible(`${BOLD}${FG_YELLOW}YOUR TEST${RESET}`, width));
		for (const line of wrapText(framed.testNote, width - 2)) {
			lines.push(padVisible(`${FG_WHITE}${line}${RESET}`, width));
		}
	}

	if (snapshot.notice) {
		lines.push(padVisible(`${FG_YELLOW}${snapshot.notice}${RESET}`, width));
	}

	const trimmed = lines.slice(0, maxHeight);
	while (trimmed.length < maxHeight) {
		trimmed.unshift(" ".repeat(width));
	}
	return trimmed;
}

function renderStatusStrip(
	selected: BoardItem | undefined,
	snapshot: BoardSnapshot,
	width: number,
): string[] {
	if (selected) {
		const left = `${FG_FAINT}writing to  ${RESET}${statusDot(selected.status, snapshot.stateLooks)} ${BOLD}${FG_WHITE}${selected.name}${RESET}`;
		const right = statusText(selected, snapshot.stateLooks);
		const lines = [renderTitledRule(width, left, right, BG_FORK)];
		const age = `${FG_FAINT}${formatAge(snapshot.nowMs - selected.updatedAtMs)} ago${RESET}`;
		if (selected.prs.length > 0) {
			const prFacts = selected.prs
				.map((pr) => {
					const watch = pr.state === "merged" ? "merged" : pr.watched ? "watched" : "unwatched";
					const watchTone = pr.watched || pr.state === "merged" ? FG_FAINT : FG_YELLOW;
					return `${prBadge(pr)} ${watchTone}${watch}${RESET}`;
				})
				.join("   ");
			lines.push(joinColumns(prFacts, age, width, BG_FORK));
		}
		if (selected.currentAction) {
			const counts = formatActionCounts(selected.actionCounts);
			const nowText = counts
				? `${FG_FAINT}now      ${RESET}${FG_ORANGE}${selected.currentAction}${RESET}  ${FG_FAINT}${counts}${RESET}`
				: `${FG_FAINT}now      ${RESET}${FG_ORANGE}${selected.currentAction}${RESET}`;
			lines.push(paintBand(nowText, width, BG_FORK));
		}
		const modelTag = `${FG_ORANGE}${selected.model || snapshot.model}${RESET}${selected.effort ? `   ${FG_FAINT}${selected.effort}${RESET}` : ""}`;
		const accountTag = `${FG_FAINT}${snapshot.account}${RESET}`;
		const folder = formatHomePath(selected.cwd) || "sessions/switchboard";
		const slash = folder.lastIndexOf("/");
		const folderTag =
			slash >= 0
				? `${FG_FAINT}${folder.slice(0, slash + 1)}${RESET}${FG_CYAN}${folder.slice(slash + 1)}${RESET}`
				: `${FG_CYAN}${folder}${RESET}`;
		const rightTags = [
			selected.tokens ? `${FG_FAINT}${formatTokens(selected.tokens)} tokens${RESET}` : "",
			selected.prs.length === 0 ? age : "",
		]
			.filter(Boolean)
			.join(`${FG_FAINT} · ${RESET}`);
		lines.push(joinColumns(`${modelTag}   ${accountTag}   ${folderTag}`, rightTags, width, BG_FORK));
		return lines;
	}

	const swDot = snapshot.switchboardStatus === "working" ? `${FG_ORANGE}●${RESET}` : `${FG_FAINT}●${RESET}`;
	const swWord = snapshot.switchboardStatus === "working" ? `${FG_GREEN}working${RESET}` : `${FG_FAINT}idle${RESET}`;
	const left = `${FG_FAINT}writing to  ${RESET}${swDot} ${BOLD}${FG_WHITE}switchboard${RESET}`;
	return [
		renderTitledRule(width, left, swWord, BG_FORK),
		paintBand(
			`${FG_FAINT}limits   ${RESET}${FG_FAINT}${snapshot.account.padEnd(10)}${RESET}${FG_FAINT}–${RESET}`,
			width,
			BG_FORK,
		),
		joinColumns(
			`${FG_ORANGE}${snapshot.model}${RESET}   ${FG_FAINT}${snapshot.effort}${RESET}   ${FG_FAINT}${snapshot.account}${RESET}   ${FG_CYAN}sessions/switchboard${RESET}`,
			`${FG_FAINT}agy${RESET}`,
			width,
			BG_FORK,
		),
	];
}

function renderForkSection(state: PaneState, width: number): string[] {
	const items = visibleItems(state);
	const hiddenIdle = state.snapshot.items.length - items.length;
	const widths = rowWidths(width, state.snapshot.account.length);
	const lines: string[] = [
		paintBand("", width, BG_FORK),
		renderTitledRule(width, `${FG_FAINT}forks  ${state.snapshot.items.length}${RESET}`, "", BG_FORK),
	];

	if (items.length === 0 && hiddenIdle === 0) {
		lines.push(paintBand(`${FG_FAINT}No forks yet. Each fork's report lands here as one line.${RESET}`, width, BG_FORK));
		return lines;
	}

	for (let idx = 0; idx < items.length; idx += 1) {
		const item = items[idx];
		const isSelected = idx === state.selected;
		const rowBg = isSelected ? BG_TARGET : BG_FORK;
		const hotkey = idx < 9 ? `${idx + 1}` : " ";
		const hotkeyText = isSelected ? `${BOLD}${INVERSE}${hotkey}${RESET}` : `${FG_FAINT}${hotkey}${RESET}`;
		const unread = item.hasNewReply ? ` ${FG_MAGENTA}◉${RESET}` : "  ";
		const testTag =
			item.checklistLeft && item.checklistLeft.left > 0
				? `  ${FG_YELLOW}${item.checklistLeft.left} of ${item.checklistLeft.total} left${RESET}`
				: item.testNote && item.status !== "needs you"
					? `  ${FG_YELLOW}test${RESET}`
					: "";
		const nameCell = `${padVisible(
			`${hotkeyText}${unread}${statusDot(item.status, state.snapshot.stateLooks)} ${isSelected ? `${BOLD}${FG_WHITE}${item.name}${RESET}` : `${FG_WHITE}${item.name}${RESET}`}${testTag}`,
			Math.max(1, widths.name - COLUMN_GAP),
		)}${" ".repeat(COLUMN_GAP)}`;
		const accountCell =
			widths.account > 0
				? `${padVisible(`${FG_FAINT}${state.snapshot.account}${RESET}`, Math.max(1, widths.account - COLUMN_GAP))}${" ".repeat(COLUMN_GAP)}`
				: "";
		const pullsCell = `${padVisible(item.prs.slice(0, 2).map(prBadge).join(" "), Math.max(1, widths.pulls - COLUMN_GAP))}${" ".repeat(COLUMN_GAP)}`;
		const stateCell = padVisible(statusText(item, state.snapshot.stateLooks), widths.state);
		lines.push(paintBand(`${nameCell}${accountCell}${pullsCell}${stateCell}`, width, rowBg));

		for (const sub of item.subforks) {
			const subWord = sub.name.startsWith(`${item.name}-`) ? sub.name.slice(item.name.length + 1) : sub.name;
			const subName = padVisible(`${FG_FAINT}   └ ${RESET}${statusDot(sub.status, state.snapshot.stateLooks)} ${FG_WHITE}${subWord}${RESET}`, widths.name);
			const subAcct = widths.account > 0 ? " ".repeat(widths.account) : "";
			const subPulls = " ".repeat(widths.pulls);
			const subState = padVisible(statusText(sub, state.snapshot.stateLooks), widths.state);
			lines.push(paintBand(`${subName}${subAcct}${subPulls}${subState}`, width, BG_FORK));
		}
	}

	if (hiddenIdle > 0) {
		lines.push(paintBand(`${FG_FAINT}   ${hiddenIdle} idle (i shows)${RESET}`, width, BG_FORK));
	}
	return lines;
}

function renderOpenPullsSection(state: PaneState, width: number): string[] {
	const pulls = state.snapshot.openPulls;
	if (pulls.length === 0) {
		return [];
	}
	const widths = rowWidths(width, state.snapshot.account.length);
	const failing = pulls.filter((one) => one.kind === "failing");
	const rest = pulls.filter((one) => one.kind !== "failing");
	const hasFold = rest.length > PULLS_INLINE;
	const counts = (["failing", "merging", "draft"] as const)
		.flatMap((kind) => {
			const n = pulls.filter((one) => one.kind === kind).length;
			if (n === 0) {
				return [];
			}
			const tone = kind === "failing" ? FG_RED : FG_FAINT;
			return [`${tone}${n} ${kind}${RESET}`];
		})
		.join(`${FG_FAINT} · ${RESET}`);

	const lines: string[] = [
		paintBand("", width, BG_FORK),
		renderTitledRule(
			width,
			`${FG_FAINT}open pull requests  ${pulls.length}${RESET}`,
			counts,
			BG_FORK,
		),
	];

	const drawRow = (one: OpenPullRow): string => {
		const num = `${pullKindTone(one.kind)}#${one.number}${RESET}`;
		const nameCell = `${padVisible(`${PULL_LEAD}${num} ${FG_WHITE}${one.title || one.repo}${RESET}`, Math.max(1, widths.name - COLUMN_GAP))}${" ".repeat(COLUMN_GAP)}`;
		const owner = one.sessionKey
			? `${FG_FAINT}${one.sessionKey}${RESET}`
			: one.author
				? `${FG_FAINT}${one.author}${RESET}`
				: "";
		const ownerCell = `${padVisible(owner, Math.max(1, widths.account + widths.pulls - COLUMN_GAP))}${" ".repeat(COLUMN_GAP)}`;
		const kindCell = padVisible(`${pullKindTone(one.kind)}${one.kind}${RESET}`, widths.state);
		return paintBand(`${nameCell}${ownerCell}${kindCell}`, width, BG_FORK);
	};

	for (const one of failing) {
		lines.push(drawRow(one));
	}
	if (!hasFold) {
		for (const one of rest) {
			lines.push(drawRow(one));
		}
	} else {
		lines.push(
			paintBand(
				`${FG_FAINT}${PULL_LEAD}p: ${state.showAllPulls ? `hide the ${rest.length} that are not failing` : `${rest.length} more that are not failing`}${RESET}`,
				width,
				BG_FORK,
			),
		);
		if (state.showAllPulls) {
			const cellsAcross = Math.max(1, Math.floor((width - PULL_LEAD.length) / PULL_CELL));
			for (let offset = 0; offset < rest.length; offset += cellsAcross) {
				const slice = rest.slice(offset, offset + cellsAcross);
				const cells = slice
					.map((one) => padVisible(`${pullKindTone(one.kind)}#${one.number}${RESET} ${FG_WHITE}${one.title || one.repo}${RESET}`, PULL_CELL))
					.join("");
				lines.push(paintBand(`${PULL_LEAD}${cells}`, width, BG_FORK));
			}
		}
	}
	return lines;
}

export function renderBoard(state: PaneState, cols: number, rows: number): string {
	const width = Math.max(40, cols);
	const height = Math.max(16, rows);
	clampSelection(state);

	const items = visibleItems(state);
	const selectedItem = items[state.selected];
	const statusLines = renderStatusStrip(selectedItem, state.snapshot, width);
	const forkLines = renderForkSection(state, width);
	const pullLines = renderOpenPullsSection(state, width);
	const footerLine = joinColumns(
		`${FG_FAINT}new forks on ${RESET}${FG_WHITE}${state.snapshot.account}${RESET}`,
		`${FG_FAINT}${state.snapshot.account} ${state.snapshot.items.length}${RESET}`,
		width,
		BG_FORK,
	);
	const hints = selectedItem?.sessionToken
		? `${FG_FAINT}enter focus · c close · i idle · p prs · y send recommend · q quit${RESET}`
		: `${FG_FAINT}↑/↓ select · 1-9 jump · i idle · p prs · y send recommend · q quit${RESET}`;
	const bottomLines = [...statusLines, ...forkLines, ...pullLines, paintBand("", width, BG_FORK), footerLine, padVisible(hints, width)];
	const upperBudget = Math.max(0, height - bottomLines.length);
	const upperLines = renderUpperArea(selectedItem, state, width, upperBudget);
	const frame = [...upperLines, ...bottomLines];
	return frame.slice(Math.max(0, frame.length - height)).join("\n");
}

function runCommand(program: string, args: string[], timeoutMs = COMMAND_TIMEOUT_MS): Promise<string | null> {
	return new Promise((resolve) => {
		execFile(
			program,
			args,
			{ encoding: "utf8", timeout: timeoutMs, maxBuffer: 4 * 1024 * 1024 },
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

let ghCache: { atMs: number; pulls: OpenPullRow[]; reposKey: string } = {
	atMs: 0,
	pulls: [],
	reposKey: "",
};

async function fetchGhOpenPulls(
	repos: string[],
	linkedPrs: Record<string, string[]>,
	watches: ReturnType<typeof readWatchesDir>,
): Promise<OpenPullRow[]> {
	if (repos.length === 0 || process.env.AGY_BOARD_NO_GH === "1") {
		return [];
	}
	const reposKey = [...repos].sort().join(",");
	if (reposKey === ghCache.reposKey && Date.now() - ghCache.atMs < GH_REFRESH_MS) {
		return ghCache.pulls;
	}
	const linkedByUrl: Record<string, string> = {};
	for (const [key, urls] of Object.entries(linkedPrs)) {
		for (const url of urls) {
			linkedByUrl[url] = key;
		}
	}
	const watchedUrls = new Set(
		watches.filter((one) => one.state === "watching" && one.pull_request).map((one) => one.pull_request!),
	);
	const all: OpenPullRow[] = [];
	await Promise.all(
		repos.slice(0, 4).map(async (repo) => {
			const [owner = "", name = ""] = repo.split("/");
			const [listOut, queueOut] = await Promise.all([
				runCommand(
					"gh",
					[
						"pr",
						"list",
						"--repo",
						repo,
						"--state",
						"open",
						"--limit",
						"100",
						"--json",
						"number,url,isDraft,state,author,statusCheckRollup,title,body",
					],
					GH_TIMEOUT_MS,
				),
				runCommand(
					"gh",
					[
						"api",
						"graphql",
						"-f",
						`query=${QUEUED_PULLS_QUERY}`,
						"-f",
						`owner=${owner}`,
						"-f",
						`name=${name}`,
						"--jq",
						"[.data.repository.pullRequests.nodes[] | select(.isInMergeQueue) | .number]",
					],
					GH_TIMEOUT_MS,
				),
			]);
			if (!listOut) {
				return;
			}
			let queued: number[] = [];
			if (queueOut) {
				try {
					const parsed = JSON.parse(queueOut) as unknown;
					if (Array.isArray(parsed)) {
						queued = parsed.filter((n): n is number => typeof n === "number");
					}
				} catch {}
			}
			all.push(...parseGhOpenPulls(repo, listOut, queued, linkedByUrl, watchedUrls));
		}),
	);
	ghCache = { atMs: Date.now(), pulls: all, reposKey };
	return all;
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
	const initial = buildBoardItems(board, sessions, records, pages, linkedPrs, watches, []);
	const ghPulls = await fetchGhOpenPulls(reposFromPulls(initial.items, linkedPrs), linkedPrs, watches);
	const { items, openPulls } = buildBoardItems(board, sessions, records, pages, linkedPrs, watches, ghPulls);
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
		checkCursor: 0,
		noteDraft: "",
		showIdle: true,
		showAllPulls: false,
		snapshot: await pollSnapshot(),
	};

	const cols = process.stdout.columns || 80;
	const rows = process.stdout.rows || 32;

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
		const h = process.stdout.rows || 32;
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
			if (action.type === "approveAsk" && action.item.recommend) {
				updateBoard(defaultSwitchboardDir(), (board) => {
					board.pendingAnswers.push({
						keyName: action.item.name,
						text: action.item.recommend!,
						atMs: Date.now(),
					});
				});
				state.snapshot.notice = `queued answer for ${action.item.name}: ${action.item.recommend}`;
				draw();
				return;
			}
			if (action.type === "judge") {
				const args = [
					"sessions",
					"page",
					"answer",
					"--id",
					action.pageId,
					"--item",
					action.itemId,
					"--verdict",
					action.verdict,
				];
				if (action.note) {
					args.push("--note", action.note);
				}
				await runCommand(cli, args);
				state.snapshot = await pollSnapshot();
				state.snapshot.notice = `marked ${action.itemId} ${action.verdict}`;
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
