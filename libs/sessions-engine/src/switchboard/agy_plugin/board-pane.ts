import { execFile } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const RESET = "\x1b[0m";
const BOLD = "\x1b[1m";
const DIM = "\x1b[2m";
const INVERSE = "\x1b[7m";
const RED = "\x1b[31m";
const GREEN = "\x1b[32m";
const YELLOW = "\x1b[33m";
const MAGENTA = "\x1b[35m";
const CYAN = "\x1b[36m";
const GRAY = "\x1b[90m";

const ANSI_PATTERN = /\x1b\[[0-9;]*[a-zA-Z]/g;
const POLL_INTERVAL_MS = 2000;
const COMMAND_TIMEOUT_MS = 3000;
const MAX_OPEN_RECORDS = 12;
const MAX_CLOSED_RECORDS = 8;

export interface RawSession {
	session: string;
	tool: string;
	title: string;
	cwd: string;
	key?: string;
	display_name?: string;
	activity?: boolean;
	prs?: string[];
}

export interface RawRecord {
	key: string;
	friendly?: string;
	cwd?: string;
	created_ms?: number;
	done?: {
		at_ms?: number;
		reason?: string;
	};
}

export interface PageAnswer {
	id: string;
	verdict: "pass" | "fail" | "skip";
	note?: string;
}

export interface PageBlock {
	kind: string;
	rows?: Array<{ label: string; value: string; tone?: string }>;
	items?: Array<{ id: string; text: string; detail?: string }>;
	steps?: Array<{ text: string; state?: string }>;
	text?: string;
	links?: Array<{ label: string; url: string }>;
}

export interface StoredPage {
	page: {
		id: string;
		owner: string;
		title: string;
		tab?: string;
		blocks?: PageBlock[];
	};
	set_ms?: number;
	updated_ms?: number;
	answers?: PageAnswer[];
}

export type ItemStatus = "working" | "needs you" | "idle" | "closed";

export interface BoardItem {
	id: string;
	name: string;
	headline: string;
	cwd: string;
	status: ItemStatus;
	prs: string[];
	sessionToken?: string;
	tool?: string;
	closed: boolean;
	closedReason?: string;
	page?: StoredPage;
	checklistLeft?: { left: number; total: number };
}

export interface BoardSnapshot {
	open: BoardItem[];
	closed: BoardItem[];
	model: string;
	effort: string;
	switchboardStatus: "working" | "idle";
	notice?: string;
}

export interface BoardState {
	selected: number;
	showClosed: boolean;
	snapshot: BoardSnapshot;
}

export type KeyAction =
	| { type: "none" }
	| { type: "focus"; item: BoardItem }
	| { type: "close"; item: BoardItem }
	| { type: "quit" };

export function stripAnsi(text: string): string {
	return text.replace(ANSI_PATTERN, "");
}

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

export function formatHomePath(dir: string, homeDir = os.homedir()): string {
	if (!dir) {
		return "";
	}
	if (homeDir && (dir === homeDir || dir.startsWith(`${homeDir}/`))) {
		return `~${dir.slice(homeDir.length)}`;
	}
	return dir;
}

export function normalizePrTag(raw: string): string {
	const trimmed = raw.trim();
	if (trimmed.startsWith("#")) {
		return trimmed;
	}
	const pullMatch = /\/pull\/(\d+)/.exec(trimmed);
	if (pullMatch) {
		return `#${pullMatch[1]}`;
	}
	if (/^\d+$/.test(trimmed)) {
		return `#${trimmed}`;
	}
	return trimmed;
}

export function parseSessionsJson(raw: string): RawSession[] {
	try {
		const parsed = JSON.parse(raw) as unknown;
		if (!Array.isArray(parsed)) {
			return [];
		}
		return parsed.filter(
			(row): row is RawSession =>
				typeof row === "object" &&
				row !== null &&
				typeof (row as RawSession).session === "string" &&
				typeof (row as RawSession).tool === "string",
		);
	} catch {
		return [];
	}
}

export function parseRecordsJson(raw: string): RawRecord[] {
	try {
		const parsed = JSON.parse(raw) as { records?: unknown };
		if (!Array.isArray(parsed?.records)) {
			return [];
		}
		return parsed.records.filter(
			(row): row is RawRecord =>
				typeof row === "object" &&
				row !== null &&
				typeof (row as RawRecord).key === "string",
		);
	} catch {
		return [];
	}
}

export function readPagesDir(pagesDir: string | undefined): StoredPage[] {
	if (!pagesDir || !fs.existsSync(pagesDir)) {
		return [];
	}
	let entries: string[];
	try {
		entries = fs.readdirSync(pagesDir).filter((name) => name.endsWith(".json"));
	} catch {
		return [];
	}
	const pages: StoredPage[] = [];
	for (const name of entries) {
		try {
			const parsed = JSON.parse(
				fs.readFileSync(path.join(pagesDir, name), "utf8"),
			) as StoredPage;
			if (parsed?.page && typeof parsed.page.id === "string") {
				pages.push(parsed);
			}
		} catch {}
	}
	pages.sort((a, b) => (b.updated_ms ?? 0) - (a.updated_ms ?? 0));
	return pages;
}

export function computeChecklistProgress(
	stored: StoredPage | undefined,
): { left: number; total: number } | undefined {
	if (!stored?.page?.blocks) {
		return undefined;
	}
	const answered = new Set((stored.answers ?? []).map((ans) => ans.id));
	let total = 0;
	let left = 0;
	for (const block of stored.page.blocks) {
		if (block.kind !== "checklist" || !Array.isArray(block.items)) {
			continue;
		}
		for (const item of block.items) {
			total += 1;
			if (!answered.has(item.id)) {
				left += 1;
			}
		}
	}
	if (total === 0) {
		return undefined;
	}
	return { left, total };
}

function statusOrder(status: ItemStatus): number {
	switch (status) {
		case "needs you":
			return 0;
		case "working":
			return 1;
		case "idle":
			return 2;
		case "closed":
			return 3;
	}
}

function isSwitchboardOwnSession(session: RawSession): boolean {
	if (session.key === "switchboard") {
		return true;
	}
	const title = (session.title ?? "").trim().toLowerCase();
	return title === "switchboard" || title === "board";
}

export function buildBoardItems(
	sessions: RawSession[],
	records: RawRecord[],
	pages: StoredPage[],
): { open: BoardItem[]; closed: BoardItem[] } {
	const pageByOwner = new Map<string, StoredPage>();
	for (const stored of pages) {
		const owner = stored.page.owner?.trim();
		if (owner && !pageByOwner.has(owner)) {
			pageByOwner.set(owner, stored);
		}
		if (!pageByOwner.has(stored.page.id)) {
			pageByOwner.set(stored.page.id, stored);
		}
	}

	const open: BoardItem[] = [];
	const closed: BoardItem[] = [];
	const seenKeys = new Set<string>();

	for (const session of sessions) {
		if (isSwitchboardOwnSession(session)) {
			continue;
		}
		const name = (
			session.key?.trim() ||
			session.display_name?.trim() ||
			session.title?.trim() ||
			session.tool
		);
		if (session.key?.trim()) {
			seenKeys.add(session.key.trim());
		}
		const page = pageByOwner.get(name);
		const checklistLeft = computeChecklistProgress(page);
		const status: ItemStatus =
			checklistLeft && checklistLeft.left > 0
				? "needs you"
				: session.activity
					? "working"
					: "idle";
		const prs = (session.prs ?? []).map(normalizePrTag).filter(Boolean);
		open.push({
			id: session.session,
			name,
			headline: session.title?.trim() || name,
			cwd: session.cwd ?? "",
			status,
			prs,
			sessionToken: session.session,
			tool: session.tool,
			closed: false,
			page,
			checklistLeft,
		});
	}

	const sortedRecords = [...records].sort(
		(a, b) => (b.created_ms ?? 0) - (a.created_ms ?? 0),
	);
	let openRecordCount = 0;
	let closedRecordCount = 0;
	for (const record of sortedRecords) {
		const key = record.key.trim();
		if (!key || key === "switchboard" || seenKeys.has(key)) {
			continue;
		}
		const page = pageByOwner.get(key);
		const checklistLeft = computeChecklistProgress(page);
		if (record.done) {
			if (closedRecordCount >= MAX_CLOSED_RECORDS) {
				continue;
			}
			closedRecordCount += 1;
			closed.push({
				id: `record:${key}`,
				name: key,
				headline: record.friendly?.trim() || key,
				cwd: record.cwd ?? "",
				status: "closed",
				prs: [],
				closed: true,
				closedReason: record.done.reason,
				page,
				checklistLeft,
			});
			continue;
		}
		if (openRecordCount >= MAX_OPEN_RECORDS) {
			continue;
		}
		openRecordCount += 1;
		seenKeys.add(key);
		const status: ItemStatus =
			checklistLeft && checklistLeft.left > 0 ? "needs you" : "idle";
		open.push({
			id: `record:${key}`,
			name: key,
			headline: record.friendly?.trim() || key,
			cwd: record.cwd ?? "",
			status,
			prs: [],
			closed: false,
			page,
			checklistLeft,
		});
	}

	open.sort((a, b) => {
		const diff = statusOrder(a.status) - statusOrder(b.status);
		if (diff !== 0) {
			return diff;
		}
		if (Boolean(a.sessionToken) !== Boolean(b.sessionToken)) {
			return a.sessionToken ? -1 : 1;
		}
		return a.name.localeCompare(b.name);
	});

	return { open, closed };
}

export function visibleItems(state: BoardState): BoardItem[] {
	return state.showClosed
		? [...state.snapshot.open, ...state.snapshot.closed]
		: state.snapshot.open;
}

export function clampSelection(state: BoardState): void {
	const items = visibleItems(state);
	if (items.length === 0) {
		state.selected = 0;
	} else if (state.selected >= items.length) {
		state.selected = items.length - 1;
	} else if (state.selected < 0) {
		state.selected = 0;
	}
}

export function handleKey(state: BoardState, rawKey: string): KeyAction {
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
	if (rawKey === "r" || rawKey === "R") {
		state.showClosed = !state.showClosed;
		clampSelection(state);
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

function statusDot(status: ItemStatus): string {
	switch (status) {
		case "working":
			return `${GREEN}●${RESET}`;
		case "needs you":
			return `${YELLOW}●${RESET}`;
		case "idle":
			return `${GRAY}●${RESET}`;
		case "closed":
			return `${GRAY}○${RESET}`;
	}
}

function statusLabel(item: BoardItem): string {
	if (item.status === "needs you" && item.checklistLeft) {
		return `${YELLOW}needs you (test)${RESET}`;
	}
	switch (item.status) {
		case "working":
			return `${GREEN}working${RESET}`;
		case "needs you":
			return `${YELLOW}needs you${RESET}`;
		case "idle":
			return `${DIM}idle${RESET}`;
		case "closed":
			return `${DIM}closed${RESET}`;
	}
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

function renderRule(width: number, label?: string): string {
	if (!label) {
		return `${GRAY}${"─".repeat(Math.max(0, width))}${RESET}`;
	}
	const suffix = ` ${label} ─`;
	const lead = Math.max(1, width - suffix.length);
	return `${GRAY}${"─".repeat(lead)}${suffix}${RESET}`;
}

function renderDetailArea(
	item: BoardItem | undefined,
	width: number,
	height: number,
	notice?: string,
): string[] {
	const lines: string[] = [];
	if (!item) {
		lines.push(`${BOLD}SWITCHBOARD${RESET}`);
		lines.push(`${DIM}No active sessions or open records.${RESET}`);
		if (notice) {
			lines.push(`${YELLOW}${notice}${RESET}`);
		}
	} else {
		const title = `${BOLD}${item.name.toUpperCase()}${RESET}`;
		lines.push(joinColumns(title, statusLabel(item), width));
		const summary = item.closedReason
			? `${item.headline} · ${item.closedReason}`
			: item.headline;
		if (summary && summary.toLowerCase() !== item.name.toLowerCase()) {
			lines.push(summary);
		}
		if (item.cwd) {
			const toolBit = item.tool ? `${DIM} · ${item.tool}${RESET}` : "";
			lines.push(`${DIM}${formatHomePath(item.cwd)}${RESET}${toolBit}`);
		}
		if (item.prs.length > 0) {
			lines.push(
				`${DIM}prs${RESET} ${MAGENTA}${item.prs.join("  ")}${RESET}`,
			);
		}
		if (item.page) {
			const page = item.page.page;
			const answers = new Map(
				(item.page.answers ?? []).map((ans) => [ans.id, ans]),
			);
			lines.push("");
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
						const ans = answers.get(check.id);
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
				} else if (block.kind === "steps" && block.steps) {
					for (const step of block.steps) {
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
				}
			}
		}
		if (notice) {
			lines.push("");
			lines.push(`${YELLOW}${notice}${RESET}`);
		}
	}

	const hints = item?.sessionToken
		? `${DIM}enter${RESET} ${GRAY}focus · ${RESET}${DIM}c${RESET} ${GRAY}close · ${RESET}${DIM}r${RESET} ${GRAY}closed · ${RESET}${DIM}1-9${RESET} ${GRAY}jump${RESET}`
		: `${DIM}↑/↓${RESET} ${GRAY}select · ${RESET}${DIM}r${RESET} ${GRAY}closed · ${RESET}${DIM}q${RESET} ${GRAY}quit${RESET}`;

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

function renderStatusStrip(snapshot: BoardSnapshot, width: number): string[] {
	const swDot =
		snapshot.switchboardStatus === "working"
			? `${GREEN}●${RESET}`
			: `${YELLOW}●${RESET}`;
	const swStatus =
		snapshot.switchboardStatus === "working"
			? `${GREEN}working${RESET}`
			: `${DIM}idle${RESET}`;
	const line1 = joinColumns(
		`${DIM}writing to${RESET} ${swDot} ${BOLD}switchboard${RESET}`,
		`${DIM}agy${RESET} ${swStatus}`,
		width,
	);
	const modelLabel = snapshot.effort
		? `${snapshot.model} ${DIM}(${snapshot.effort})${RESET}`
		: snapshot.model;
	const line2 = padVisible(
		`${modelLabel}   ${CYAN}sessions/switchboard${RESET}`,
		width,
	);
	return [renderRule(width), line1, line2, renderRule(width)];
}

function renderListArea(
	state: BoardState,
	width: number,
	maxRows: number,
): string[] {
	const items = visibleItems(state);
	const lines: string[] = [];
	const listBudget = Math.max(0, maxRows - 2);
	const shown = items.slice(0, listBudget);
	for (let idx = 0; idx < shown.length; idx += 1) {
		const item = shown[idx];
		const selected = idx === state.selected;
		const num = `${idx + 1}:`;
		const prefix = selected ? `${BOLD}${INVERSE}${num}${RESET}` : `${DIM}${num}${RESET}`;
		const nameText = selected ? `${BOLD}${item.name}${RESET}` : item.name;
		const checkBit =
			item.checklistLeft && item.checklistLeft.left > 0
				? ` ${YELLOW}${item.checklistLeft.left} of ${item.checklistLeft.total} left${RESET}`
				: "";
		const left = `${prefix} ${statusDot(item.status)} ${nameText}${checkBit}`;
		const prBit =
			item.prs.length > 0 ? `${MAGENTA}${item.prs.join(" ")}${RESET}  ` : "";
		const right = `${prBit}${statusLabel(item)}`;
		lines.push(joinColumns(left, right, width));
	}
	if (items.length === 0 && listBudget > 0) {
		lines.push(padVisible(`${DIM}no live sessions${RESET}`, width));
	}
	const closedCount = state.snapshot.closed.length;
	const closedText = state.showClosed
		? `${DIM}${closedCount} closed (showing · r hides)${RESET}`
		: `${DIM}${closedCount} closed${RESET}`;
	lines.push(padVisible(closedText, width));
	lines.push(renderRule(width, "switchboard"));
	return lines;
}

export function renderBoard(
	state: BoardState,
	cols: number,
	rows: number,
): string {
	const width = Math.max(24, cols);
	const height = Math.max(12, rows);
	clampSelection(state);

	const statusLines = renderStatusStrip(state.snapshot, width);
	const items = visibleItems(state);
	const desiredListHeight = Math.min(
		Math.max(items.length, 1) + 2,
		Math.max(4, Math.floor(height * 0.45)),
	);
	const detailHeight = Math.max(4, height - statusLines.length - desiredListHeight);
	const actualListHeight = Math.max(2, height - statusLines.length - detailHeight);

	const selectedItem = items[state.selected];
	const detailLines = renderDetailArea(
		selectedItem,
		width,
		detailHeight,
		state.snapshot.notice,
	);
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

async function pollSnapshot(): Promise<BoardSnapshot> {
	const cli = process.env.QOL_CLI_SESSIONS || "qol";
	const [sessionsOut, recordsOut] = await Promise.all([
		runCommand(cli, ["sessions", "list", "--json"]),
		runCommand(cli, ["sessions", "record", "list"]),
	]);
	const sessions = sessionsOut ? parseSessionsJson(sessionsOut) : [];
	const records = recordsOut ? parseRecordsJson(recordsOut) : [];
	const pages = readPagesDir(process.env.QOL_SWITCHBOARD_PAGES);
	const { open, closed } = buildBoardItems(sessions, records, pages);
	const switchboardStatus = open.some((item) => item.status === "working")
		? "working"
		: "idle";
	return {
		open,
		closed,
		model: process.env.QOL_SWITCHBOARD_MODEL || "agy",
		effort: process.env.QOL_SWITCHBOARD_EFFORT || "medium",
		switchboardStatus,
	};
}

async function main(): Promise<void> {
	const once = process.argv.includes("--once");
	const state: BoardState = {
		selected: 0,
		showClosed: false,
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
		const next = await pollSnapshot();
		state.snapshot = next;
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
				const out = await runCommand(cli, [
					"sessions",
					"focus",
					action.item.sessionToken,
				]);
				state.snapshot.notice =
					out === null
						? `failed to focus ${action.item.name}`
						: `focused ${action.item.name}`;
				draw();
				return;
			}
			if (action.type === "close" && action.item.sessionToken) {
				const out = await runCommand(cli, [
					"sessions",
					"close",
					action.item.sessionToken,
				]);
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
