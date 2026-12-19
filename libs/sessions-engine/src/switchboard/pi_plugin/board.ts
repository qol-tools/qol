export const KEY_LIMIT = 24;
export const SUBFORK_WORD_LIMIT = 12;
export const MAX_INLINE_FORK_ROWS = 6;
export const OVERLAY_LIST_WINDOW = 12;
export const HANDOFF_PREFIX = "The user typed this to you in the switchboard chat:";
export const PEER_MESSAGE_PREFIX = "[qol session] Message from ";

export interface InlineTheme {
	fg(color: string, text: string): string;
	bold(text: string): string;
}

export type ForkNeedKind = "answer" | "test" | "unblock" | "nothing";
export type ForkStatus = "working" | "waiting" | "needs you" | "stopped mid-turn" | "idle";

export interface ForkPr {
	number: number;
	repo?: string;
	url?: string;
	state: "open" | "merged" | "closed";
	checksPassed?: number;
	checksTotal?: number;
	checksFailed?: number;
	reviewFailed?: boolean;
	liveTestNeeded?: boolean;
	autoMerge?: boolean;
	merging?: boolean;
	watched?: boolean;
	mergeCommit?: string;
	helpedBy?: string;
}

export interface ToolTrace {
	name: string;
	summary: string;
	output?: string;
	atMs: number;
}

export interface ChatEntry {
	role: "user" | "assistant" | "system";
	text: string;
	atMs: number;
}

export interface ForkRow {
	id: string;
	keyName: string;
	parentId?: string;
	subforkWord?: string;
	friendly: string;
	project: string;
	sessionFile: string;
	model: string;
	effort: string;
	account?: string;
	workingOn?: string;
	doneWhen?: string;
	needs: ForkNeedKind;
	ask?: string;
	recommend?: string;
	testNote?: string;
	report?: string;
	status: ForkStatus;
	doing?: string;
	unread: boolean;
	closed: boolean;
	closedAtMs?: number;
	lastActiveMs: number;
	tokensUsed: number;
	prs: ForkPr[];
	recentTools: ToolTrace[];
	toolCounts: Record<string, number>;
	messages: ChatEntry[];
	watchUrls: string[];
}

export interface BoardState {
	version: 1;
	forks: ForkRow[];
	closedOrder: string[];
	newForksAccount?: string;
	writingToKey?: string;
}

export interface CommandNode {
	name: string;
	about: string;
	current: boolean;
	children: CommandNode[];
}

export type PromptRoute =
	| { kind: "sb"; args: string[] }
	| { kind: "focus"; keyName: string }
	| { kind: "send"; keyName: string; message: string }
	| { kind: "lead"; text: string };

export function emptyBoard(): BoardState {
	return {
		version: 1,
		forks: [],
		closedOrder: [],
	};
}

export function validateKeyName(name: string): string | null {
	const trimmed = name.trim();
	if (trimmed.length === 0) {
		return "key_name must not be empty";
	}
	if (trimmed.length > KEY_LIMIT) {
		return `key_name \`${trimmed}\` exceeds ${KEY_LIMIT} characters`;
	}
	if (trimmed === "switchboard") {
		return "the key `switchboard` is reserved";
	}
	if (!/^[a-z0-9][a-z0-9-]*$/.test(trimmed)) {
		return `key_name \`${trimmed}\` must contain only lowercase letters, digits and hyphens`;
	}
	return null;
}

export function validateSubforkWord(word: string): string | null {
	const trimmed = word.trim();
	if (trimmed.length === 0) {
		return "subfork word must not be empty";
	}
	if (trimmed.length > SUBFORK_WORD_LIMIT) {
		return `subfork word \`${trimmed}\` exceeds ${SUBFORK_WORD_LIMIT} characters`;
	}
	if (!/^[a-z0-9]+$/.test(trimmed)) {
		return `subfork word \`${trimmed}\` must be one lowercase alphanumeric word`;
	}
	return null;
}

export function firstSentence(text: string): string {
	const cleaned = text.replace(/\s+/g, " ").trim();
	if (cleaned.length === 0) {
		return "";
	}
	const end = cleaned.search(/[.!?](?:\s|$)/);
	const sentence = end === -1 ? cleaned : cleaned.slice(0, end + 1);
	if (sentence.length <= 160) {
		return sentence;
	}
	return `${sentence.slice(0, 157)}...`;
}

export function effectiveStatus(row: ForkRow): ForkStatus {
	if (row.status === "stopped mid-turn") {
		return "stopped mid-turn";
	}
	if (row.needs === "answer" || row.needs === "unblock") {
		return "needs you";
	}
	if (row.status === "working") {
		return "working";
	}
	if (row.status === "waiting" || row.watchUrls.length > 0) {
		return "waiting";
	}
	return "idle";
}

function statusPriority(row: ForkRow): number {
	const state = effectiveStatus(row);
	switch (state) {
		case "needs you":
			return 0;
		case "stopped mid-turn":
			return 1;
		case "working":
			return 2;
		case "waiting":
			return 3;
		case "idle":
			return 4;
	}
}

export function topLevelForks(state: BoardState, includeClosed: boolean): ForkRow[] {
	const visible = state.forks.filter((row) => !row.parentId && (includeClosed || !row.closed));
	return [...visible].sort((left, right) => {
		if (left.closed !== right.closed) {
			return left.closed ? 1 : -1;
		}
		if (!left.closed) {
			const prio = statusPriority(left) - statusPriority(right);
			if (prio !== 0) {
				return prio;
			}
			return right.lastActiveMs - left.lastActiveMs;
		}
		return (right.closedAtMs ?? 0) - (left.closedAtMs ?? 0);
	});
}

export function childForks(state: BoardState, parentId: string, includeClosed: boolean): ForkRow[] {
	return state.forks.filter((row) => row.parentId === parentId && (includeClosed || !row.closed));
}

export function closedForks(state: BoardState): ForkRow[] {
	const closed = state.forks.filter((row) => !row.parentId && row.closed);
	const byId = new Map(closed.map((row) => [row.id, row]));
	const ordered: ForkRow[] = [];
	for (const id of [...state.closedOrder].reverse()) {
		const found = byId.get(id);
		if (found) {
			ordered.push(found);
			byId.delete(id);
		}
	}
	for (const row of byId.values()) {
		ordered.push(row);
	}
	return ordered;
}

export function resolveForkByQuery(state: BoardState, query: string): ForkRow | undefined {
	const trimmed = query.trim();
	return state.forks.find((row) => row.keyName === trimmed || row.id === trimmed);
}

export function resolveKeyMatch(token: string, openKeys: string[]): string | null {
	const clean = token.trim();
	if (clean.length === 0) {
		return null;
	}
	if (openKeys.includes(clean)) {
		return clean;
	}
	if (clean.endsWith(":")) {
		const prefix = clean.slice(0, -1);
		if (prefix.length === 0) {
			return null;
		}
		const byPrefix = openKeys.filter((key) => key.startsWith(prefix));
		if (byPrefix.length === 1) {
			return byPrefix[0];
		}
		const byWord = openKeys.filter((key) =>
			key
				.split("-")
				.slice(1)
				.some((part) => part.startsWith(prefix)),
		);
		if (byWord.length === 1) {
			return byWord[0];
		}
	}
	return null;
}

export function completeKeyNames(prefix: string, forks: ForkRow[]): string[] {
	const keys = forks.filter((row) => !row.closed).map((row) => row.keyName);
	if (prefix.length === 0) {
		return keys;
	}
	const lower = prefix.toLowerCase();
	const front = keys.filter((key) => key.toLowerCase().startsWith(lower));
	const middle = keys.filter(
		(key) =>
			!front.includes(key) &&
			key
				.toLowerCase()
				.split("-")
				.slice(1)
				.some((part) => part.startsWith(lower)),
	);
	return [...front, ...middle];
}

export function routePrompt(
	input: string,
	writingTo: string | undefined,
	openForks: ForkRow[],
): PromptRoute {
	const openKeys = openForks.filter((row) => !row.closed).map((row) => row.keyName);
	if (input.startsWith(" ")) {
		const afterSpace = input.slice(1);
		const trimmed = afterSpace.trimStart();
		const match = /^(\S+)([\s\S]*)$/.exec(trimmed);
		if (!match) {
			return { kind: "lead", text: input };
		}
		const first = match[1];
		const rest = match[2].replace(/^\s+/, "");
		if (first === "sb") {
			const args = rest.length === 0 ? [] : rest.split(/\s+/);
			return { kind: "sb", args };
		}
		const matchedKey = resolveKeyMatch(first, openKeys);
		if (matchedKey) {
			if (rest.length === 0) {
				return { kind: "focus", keyName: matchedKey };
			}
			return { kind: "send", keyName: matchedKey, message: rest };
		}
		if (rest.length === 0 && first.length >= 2) {
			const byPrefix = openKeys.filter((key) => key.startsWith(first));
			if (byPrefix.length === 1) {
				return { kind: "focus", keyName: byPrefix[0] };
			}
		}
		return { kind: "lead", text: input };
	}
	if (writingTo && openKeys.includes(writingTo)) {
		return { kind: "send", keyName: writingTo, message: input };
	}
	return { kind: "lead", text: input };
}

export function formatActionCounts(counts: Record<string, number>): string {
	const parts: string[] = [];
	if ((counts.search ?? 0) > 0) {
		parts.push(`searched ${counts.search} ${counts.search === 1 ? "pattern" : "patterns"}`);
	}
	if ((counts.read ?? 0) > 0) {
		parts.push(`read ${counts.read} ${counts.read === 1 ? "file" : "files"}`);
	}
	if ((counts.edit ?? 0) > 0) {
		parts.push(`edited ${counts.edit} ${counts.edit === 1 ? "file" : "files"}`);
	}
	if ((counts.bash ?? 0) > 0) {
		parts.push(`ran ${counts.bash} ${counts.bash === 1 ? "command" : "commands"}`);
	}
	if ((counts.other ?? 0) > 0) {
		parts.push(`called ${counts.other} ${counts.other === 1 ? "tool" : "tools"}`);
	}
	return parts.join(", ");
}

export function countBucketForTool(toolName: string): string {
	switch (toolName) {
		case "grep":
		case "find":
		case "ls":
			return "search";
		case "read":
			return "read";
		case "edit":
		case "write":
			return "edit";
		case "bash":
			return "bash";
		default:
			return "other";
	}
}

export function extractPrUrls(command: string): string[] {
	const urls: string[] = [];
	const pattern = /https:\/\/github\.com\/[^\s"']+\/pull\/\d+/g;
	for (const match of command.matchAll(pattern)) {
		if (!urls.includes(match[0])) {
			urls.push(match[0]);
		}
	}
	return urls;
}

export function shellQuote(value: string): string {
	if (/^[a-zA-Z0-9_./:-]+$/.test(value)) {
		return value;
	}
	return `'${value.replace(/'/g, `'\\''`)}'`;
}

export function rewritePrWatchCommand(
	command: string,
	forkId: string,
	cliSessionsBin: string,
): string | null {
	if (!command.includes("pr-watch.cjs") || command.includes("fork-watch")) {
		return null;
	}
	const urls = extractPrUrls(command);
	if (urls.length === 0) {
		return null;
	}
	const pr = urls[0];
	const quotedCli = shellQuote(cliSessionsBin);
	const quotedPr = shellQuote(pr);
	const quotedAgent = shellQuote(forkId);
	return `${quotedCli} fork-watch --agent ${quotedAgent} --pr ${quotedPr}`;
}

export function isPollutedForkRow(row: Partial<ForkRow> | null | undefined): boolean {
	if (!row || typeof row !== "object") {
		return true;
	}
	if (typeof row.id !== "string" || typeof row.keyName !== "string") {
		return true;
	}
	if (typeof row.sessionFile === "string" && /(?:^|[\\/])\.claude(?:[\\/]|$)/i.test(row.sessionFile)) {
		return true;
	}
	if (row.id.startsWith("rec-")) {
		return true;
	}
	if (!row.id.startsWith("pi-")) {
		return true;
	}
	return false;
}

export function sanitizeBoardState(
	parsed: Partial<BoardState> | null | undefined,
): { state: BoardState; removed: number } {
	if (!parsed || typeof parsed !== "object") {
		return { state: emptyBoard(), removed: 0 };
	}
	const rawForks = Array.isArray(parsed.forks) ? parsed.forks : [];
	const forks = rawForks.filter((row): row is ForkRow => !isPollutedForkRow(row));
	const removed = rawForks.length - forks.length;
	const validIds = new Set(forks.map((row) => row.id));
	const rawClosed = Array.isArray(parsed.closedOrder) ? parsed.closedOrder : [];
	const closedOrder = rawClosed.filter((id): id is string => typeof id === "string" && validIds.has(id));
	return {
		state: {
			version: 1,
			forks,
			closedOrder,
			newForksAccount: typeof parsed.newForksAccount === "string" ? parsed.newForksAccount : undefined,
			...(typeof parsed.writingToKey === "string" ? { writingToKey: parsed.writingToKey } : {}),
		},
		removed,
	};
}

export function activeSubforkCount(state: BoardState, parentId: string): number {
	return childForks(state, parentId, false).filter((sub) => {
		const status = effectiveStatus(sub);
		return status === "working" || status === "waiting" || status === "needs you";
	}).length;
}

export function formatAge(elapsedMs: number): string {
	const seconds = Math.max(0, Math.floor(elapsedMs / 1000));
	if (seconds < 10) {
		return "now";
	}
	if (seconds < 60) {
		return `${seconds}s`;
	}
	const minutes = Math.floor(seconds / 60);
	if (minutes < 60) {
		return `${minutes}m`;
	}
	const hours = Math.floor(minutes / 60);
	if (hours < 24) {
		return `${hours}h`;
	}
	return `${Math.floor(hours / 24)}d`;
}

export function formatTokens(tokens: number): string {
	if (tokens < 1000) {
		return String(tokens);
	}
	if (tokens < 1_000_000) {
		return `${(tokens / 1000).toFixed(1)}k`;
	}
	return `${(tokens / 1_000_000).toFixed(1)}m`;
}

export function formatPrBadge(pr: ForkPr, theme: InlineTheme): string {
	const label = `#${pr.number}`;
	if (pr.state !== "open") {
		return theme.fg("dim", label);
	}
	if (pr.reviewFailed || (pr.checksFailed ?? 0) > 0 || pr.watched === false) {
		return theme.fg("error", label);
	}
	if (pr.liveTestNeeded) {
		return theme.fg("warning", label);
	}
	return theme.fg("accent", label);
}

export function formatStateBadge(row: ForkRow, state: BoardState, theme: InlineTheme): string {
	const status = effectiveStatus(row);
	if (status === "needs you") {
		return theme.fg("warning", row.testNote ? "needs you (test)" : "needs you");
	}
	if (status === "stopped mid-turn") {
		return theme.fg("error", "stopped mid-turn");
	}
	const activeSubs = activeSubforkCount(state, row.id);
	if (status === "working") {
		return theme.fg("success", "working");
	}
	if (activeSubs > 0) {
		return theme.fg("accent", `waits on ${activeSubs}`);
	}
	if (status === "waiting") {
		const prSuffix = row.watchUrls.length > 0 ? ` #${row.watchUrls[0].split("/").pop() ?? ""}` : "";
		return theme.fg("accent", `waiting${prSuffix}`);
	}
	return theme.fg("dim", "idle");
}

export function formatStatusDot(row: ForkRow, isWritingTo: boolean, theme: InlineTheme): string {
	if (isWritingTo) {
		return theme.fg("warning", "●");
	}
	const status = effectiveStatus(row);
	if (status === "needs you") {
		return theme.fg("warning", "●");
	}
	if (status === "stopped mid-turn") {
		return theme.fg("error", "●");
	}
	if (status === "working") {
		return theme.fg("success", "●");
	}
	if (status === "waiting") {
		return theme.fg("accent", "●");
	}
	return theme.fg("dim", "○");
}

function padRight(text: string, width: number): string {
	return text.length >= width ? text.slice(0, width) : `${text}${" ".repeat(width - text.length)}`;
}

export function formatForkRowLine(
	row: ForkRow,
	index: number,
	state: BoardState,
	writingToKey: string | undefined,
	width: number,
	theme: InlineTheme,
	truncate: (line: string, maxWidth: number) => string = (line, maxWidth) => line.slice(0, maxWidth),
): string {
	const num = index >= 0 && index < 9 ? `${index + 1}` : "·";
	const isWriting = writingToKey === row.keyName;
	const dot = formatStatusDot(row, isWriting, theme);
	const subCount = childForks(state, row.id, false).length;
	const subTag = subCount > 0 ? theme.fg("dim", ` +${subCount}`) : "";
	const unreadTag = row.unread && !isWriting ? theme.fg("accent", " ◉") : "";
	const testTag = row.testNote ? theme.fg("warning", " test") : "";
	const prTags = row.prs
		.slice(0, 3)
		.map((pr) => formatPrBadge(pr, theme))
		.join(" ");
	const right = [prTags, formatStateBadge(row, state, theme)].filter(Boolean).join("  ");
	const keyDisplay = isWriting ? theme.bold(padRight(row.keyName, 24)) : padRight(row.keyName, 24);
	const left = `${theme.fg("dim", num)} ${dot} ${keyDisplay}${subTag}${unreadTag}${testTag}`;
	return truncate(`${left}  ${right}`, width);
}

export function renderInlineBoardLines(
	state: BoardState,
	writingToKey: string | undefined,
	width: number,
	theme: InlineTheme,
	maxRows = MAX_INLINE_FORK_ROWS,
	truncate: (line: string, maxWidth: number) => string = (line, maxWidth) => line.slice(0, maxWidth),
): string[] {
	const rows = topLevelForks(state, false);
	if (rows.length === 0) {
		return [];
	}
	const closed = closedForks(state);
	const lines: string[] = [];

	if (writingToKey) {
		lines.push(
			truncate(
				theme.fg("accent", `writing to ${writingToKey}`) +
					theme.fg("dim", " · esc on empty leaves · ctrl+x tab board"),
				width,
			),
		);
	}

	const detailed =
		(writingToKey ? rows.find((r) => r.keyName === writingToKey) : undefined) ??
		rows.find((r) => effectiveStatus(r) === "needs you") ??
		rows.find((r) => effectiveStatus(r) === "stopped mid-turn");

	if (detailed) {
		if (detailed.ask) {
			lines.push(
				truncate(
					`${theme.fg("warning", `${detailed.keyName}:`)} ${detailed.ask}${
						detailed.recommend ? theme.fg("dim", ` (rec: ${detailed.recommend})`) : ""
					}`,
					width,
				),
			);
		} else if (writingToKey && (detailed.doing || detailed.report)) {
			lines.push(
				truncate(
					`${theme.fg("dim", "now")} ${theme.fg("accent", detailed.doing ?? detailed.report ?? "")}`,
					width,
				),
			);
		}
	}

	if (lines.length > 0) {
		lines.push(theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 90)))));
	}

	const limit = Math.max(1, maxRows);
	let visible: Array<{ row: ForkRow; index: number }>;
	if (rows.length <= limit) {
		visible = rows.map((row, index) => ({ row, index }));
	} else {
		visible = rows.slice(0, limit).map((row, index) => ({ row, index }));
		if (writingToKey) {
			const focusedIdx = rows.findIndex((r) => r.keyName === writingToKey);
			if (focusedIdx >= limit) {
				visible[limit - 1] = { row: rows[focusedIdx], index: focusedIdx };
			}
		}
	}

	for (const { row, index } of visible) {
		lines.push(formatForkRowLine(row, index, state, writingToKey, width, theme, truncate));
	}

	const hiddenCount = rows.length - visible.length;
	const footerBits: string[] = [];
	if (hiddenCount > 0) {
		footerBits.push(`+${hiddenCount} more`);
	}
	if (closed.length > 0) {
		footerBits.push(`${closed.length} closed`);
	}
	if (footerBits.length > 0) {
		footerBits.push("ctrl+x tab board");
		lines.push(truncate(theme.fg("dim", footerBits.join(" · ")), width));
	}

	return lines;
}
