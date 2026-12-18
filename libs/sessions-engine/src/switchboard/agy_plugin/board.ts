import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

export const BOARD_FILE = "agy-board.json";
export const LOCK_FILE = "agy-board.lock";
export const MAX_KEY_LEN = 24;
export const MAX_SUBFORK_WORD = 12;
export const MAX_FULL_KEY_LEN = 64;
export const USER_TYPED_PREFIX = "The user typed this to you in the switchboard chat:";
export const CLOSED_REASON = "Closed by the user.";

const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 2_000;
const LOCK_POLL_MS = 15;
const MAX_HEADLINE_LEN = 80;
const MAX_OPEN_RECORDS = 12;
const KEY_PATTERN = /^[a-z0-9][a-z0-9-]*$/;
const LINKED_KEY_PATTERN = /^([A-Za-z0-9_.-]{1,64})\.json$/;
const MODEL_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9_.[\]-]*$/;
const CONVENTIONAL_LEAD_PATTERN = /^[A-Za-z]+(?:\([^)]*\))?!?:\s+/;
const SESSION_LINE_PATTERN = /^Session:\s*(\S+)$/i;
const PR_URL_PATTERN = /https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/pull\/(\d+)/g;
const PROJECT_LINE_PATTERN = /^\s*Project:\s*(.+?)\s*$/;
const LAUNCHER_LINE_PATTERN = /^Launcher:\s*(.+?)\s*$/;
const MODEL_LINE_PATTERN = /^\s*Model:\s*(.+?)\s*$/;
const ACCOUNT_LINE_PATTERN = /^\s*Account:\s*(.+?)\s*$/;
const SENDER_PATTERN = /sender=([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/i;
const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const IGNORABLE_PATTERN = /[\u200B-\u200F\u202A-\u202E\u2060-\u206F\uFEFF]/g;
const ANSI_PATTERN = /\x1b\[[0-9;]*[a-zA-Z]/g;

export type NeedKind = "answer" | "test" | "unblock" | "nothing";
export type ForkStatus = "needs you" | "failed" | "stopped" | "working" | "waiting" | "idle";

export interface StatedNeed {
	needs: NeedKind;
	ask?: string;
	recommend?: string;
	test?: string;
	atMs: number;
}

export interface ForkTask {
	workingOn: string;
	doneWhen: string;
	atMs: number;
}

export interface ForkPr {
	url: string;
	number: number;
	repo: string;
	state: "open" | "merged" | "closed";
	watched: boolean;
	mergeCommit?: string;
	ownerKey?: string;
}

export interface ForkRow {
	conversationId: string;
	keyName: string;
	friendly: string;
	project: string;
	parentConversationId?: string;
	parentKey?: string;
	model?: string;
	effort?: string;
	transcriptPath?: string;
	isWorking: boolean;
	isRunOver?: boolean;
	isInterrupted?: boolean;
	isFailed?: boolean;
	isAssumed?: boolean;
	closed?: boolean;
	closedReason?: string;
	hasNewReply?: boolean;
	contextInjected?: boolean;
	recordLinked?: boolean;
	startedByUser?: boolean;
	statedThisTurn?: boolean;
	holdBackNothing?: boolean;
	stated?: StatedNeed;
	testNote?: string;
	task?: ForkTask;
	headline?: string;
	report?: string;
	prs: string[];
	currentAction?: string;
	actionCounts: Record<string, number>;
	inputTokens?: number;
	cacheReadTokens?: number;
	outputTokens?: number;
	startedAtMs: number;
	updatedAtMs: number;
	turnStartedAtMs?: number;
}

export interface PendingSpawn {
	id: string;
	parentConversationId: string;
	parentKey?: string;
	keyName: string;
	friendly: string;
	project: string;
	model?: string;
	promptSnippet: string;
	createdAtMs: number;
}

export interface HandoffNotice {
	id: string;
	fromKey: string;
	toKey?: string;
	keyName?: string;
	friendly?: string;
	project?: string;
	problem: string;
	createdAtMs: number;
}

export interface UnannouncedReport {
	keyName: string;
	headline: string;
	atMs: number;
}

export interface BoardState {
	version: 1;
	launchId?: string;
	switchboardConversationId?: string;
	writingToKey?: string;
	newForksAccount?: string;
	forks: ForkRow[];
	pendingSpawns: PendingSpawn[];
	handoffs: HandoffNotice[];
	unannouncedReports: UnannouncedReport[];
	pendingAnswers: Array<{ keyName: string; text: string; atMs: number }>;
	updatedAtMs: number;
}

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

export interface RawWatch {
	id: string;
	agent_id: string;
	conversation?: string;
	name?: string;
	pull_request?: string;
	state: "watching" | "exited" | "delivered" | "failed";
	merge_commit?: string;
}

export interface PageAnswer {
	item: string;
	verdict: "pass" | "fail" | "skip";
	note?: string;
	at_ms?: number;
}

export interface PageBlock {
	kind: string;
	rows?: Array<{ label: string; value: string; tone?: string }>;
	items?: Array<{ id?: string; text: string; detail?: string; state?: string; label?: string; url?: string }>;
	text?: string;
	tone?: string;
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

export interface StateLook {
	state: string;
	color: string;
	bold: boolean;
}

export interface TranscriptMeta {
	senderId?: string;
	model?: string;
	inputTokens?: number;
	cacheReadTokens?: number;
	outputTokens?: number;
	lastAssistantText?: string;
	lastSystemPromptText?: string;
	hasUserInput: boolean;
}

export interface ParsedRole {
	keyName: string;
	friendly: string;
	description: string;
}

export interface BoardItem {
	id: string;
	name: string;
	friendly: string;
	headline: string;
	cwd: string;
	status: ForkStatus;
	stateLabel: string;
	needsUser: boolean;
	testNote?: string;
	ask?: string;
	recommend?: string;
	workingOn?: string;
	doneWhen?: string;
	currentAction?: string;
	actionCounts: Record<string, number>;
	prs: ForkPr[];
	sessionToken?: string;
	conversationId?: string;
	parentConversationId?: string;
	parentKey?: string;
	tool?: string;
	model?: string;
	effort?: string;
	tokens?: number;
	hasNewReply?: boolean;
	updatedAtMs: number;
	activeSubforks: number;
	subforks: BoardItem[];
	page?: StoredPage;
	checklistLeft?: { left: number; failed: number; total: number };
	isFork: boolean;
}

export type OpenPullKind = "failing" | "open" | "merging" | "draft";

export interface OpenPullRow {
	url: string;
	number: number;
	repo: string;
	title: string;
	author: string;
	sessionKey?: string;
	kind: OpenPullKind;
	checksPassed: number;
	checksTotal: number;
	checksFailed: number;
	watched: boolean;
	state: "open" | "merged" | "closed" | "draft";
	mergeCommit?: string;
}

export function emptyBoard(nowMs = Date.now()): BoardState {
	return {
		version: 1,
		forks: [],
		pendingSpawns: [],
		handoffs: [],
		unannouncedReports: [],
		pendingAnswers: [],
		updatedAtMs: nowMs,
	};
}

export function isUuid(value: string | undefined): value is string {
	return typeof value === "string" && UUID_PATTERN.test(value.trim());
}

export function stripAnsi(text: string): string {
	return text.replace(ANSI_PATTERN, "");
}

export function validateKeyName(name: string): string | null {
	const trimmed = name.trim();
	if (!trimmed) {
		return "key-name is empty";
	}
	if (trimmed.length > MAX_KEY_LEN) {
		return `key-name \`${trimmed}\` is ${trimmed.length} chars; maximum is ${MAX_KEY_LEN}`;
	}
	if (!KEY_PATTERN.test(trimmed)) {
		return `key-name \`${trimmed}\` must start with a lowercase letter or digit and use only lowercase letters, digits and hyphens`;
	}
	if (trimmed === "switchboard") {
		return "`switchboard` is reserved for the switchboard itself";
	}
	if (trimmed.startsWith("switchboard-")) {
		return "top-level fork key-names must not start with `switchboard-`";
	}
	return null;
}

export function validateSubforkWord(word: string): string | null {
	const trimmed = word.trim();
	if (!trimmed) {
		return "sub-fork word is empty";
	}
	if (trimmed.length > MAX_SUBFORK_WORD) {
		return `sub-fork word \`${trimmed}\` is ${trimmed.length} chars; maximum is ${MAX_SUBFORK_WORD}`;
	}
	if (!KEY_PATTERN.test(trimmed) || trimmed.includes("-")) {
		return `sub-fork word \`${trimmed}\` must be one lowercase alphanumeric word`;
	}
	return null;
}

export function parseRole(role: string): { parsed?: ParsedRole; error?: string } {
	const trimmed = role.trim();
	const colon = trimmed.indexOf(":");
	if (colon === -1) {
		return {
			error: "Role must be written `<key-name>: <friendly description>` so the fork gets a stable key on the board.",
		};
	}
	const keyName = trimmed.slice(0, colon).trim();
	const friendly = trimmed.slice(colon + 1).trim();
	if (!friendly) {
		return {
			error: "Role must include a short friendly description after `<key-name>:`.",
		};
	}
	return {
		parsed: {
			keyName,
			friendly,
			description: `${keyName}: ${friendly}`,
		},
	};
}

export function parseProjectLine(prompt: string): { path?: string; error?: string } {
	const firstLine = prompt.split("\n", 1)[0] ?? "";
	const match = PROJECT_LINE_PATTERN.exec(firstLine);
	if (!match) {
		return {
			error: "The prompt's first line must be `Project: <absolute path of an existing project folder>`.",
		};
	}
	const written = match[1].trim();
	if (!path.isAbsolute(written)) {
		return {
			error: `\`${written}\` is not an absolute path. Start the prompt with \`Project: <absolute path>\`.`,
		};
	}
	if (!fs.existsSync(written)) {
		return {
			error: `\`${written}\` is not an existing directory.`,
		};
	}
	let stat: fs.Stats;
	try {
		stat = fs.statSync(written);
	} catch (error) {
		return { error: `\`${written}\` cannot be inspected (${String(error)}).` };
	}
	if (!stat.isDirectory()) {
		return { error: `\`${written}\` is not a directory.` };
	}
	let resolved: string;
	try {
		resolved = fs.realpathSync.native(written);
	} catch (error) {
		return { error: `\`${written}\` cannot be resolved (${String(error)}).` };
	}
	if (resolved !== written) {
		return {
			error: `\`${written}\` is not the folder's canonical spelling. Start the prompt with \`Project: ${resolved}\` instead.`,
		};
	}
	return { path: resolved };
}

export function parseModelLine(prompt: string): string | undefined {
	const lines = prompt.split("\n");
	let idx = 1;
	if (idx < lines.length && LAUNCHER_LINE_PATTERN.test(lines[idx].trim())) {
		idx += 1;
	}
	if (idx < lines.length && ACCOUNT_LINE_PATTERN.test(lines[idx].trim())) {
		idx += 1;
	}
	const line = lines[idx];
	if (line === undefined) {
		return undefined;
	}
	const match = MODEL_LINE_PATTERN.exec(line.replace(/^\uFEFF/, ""));
	if (!match) {
		return undefined;
	}
	const candidate = match[1].trim();
	return MODEL_ID_PATTERN.test(candidate) ? candidate : undefined;
}

export function parseAccountLine(prompt: string): string | undefined {
	const lines = prompt.split("\n");
	let idx = 1;
	if (idx < lines.length && LAUNCHER_LINE_PATTERN.test(lines[idx].trim())) {
		idx += 1;
	}
	const line = lines[idx];
	if (line === undefined) {
		return undefined;
	}
	const match = ACCOUNT_LINE_PATTERN.exec(line.replace(/^\uFEFF/, ""));
	if (!match) {
		return undefined;
	}
	const candidate = match[1].trim();
	return candidate || undefined;
}

export function withLauncher(prompt: string, launcher: string): string {
	const lines = prompt.split("\n");
	if (lines.length === 0) {
		return `Launcher: ${launcher}`;
	}
	const rest = lines.slice(1);
	if (rest.length > 0 && LAUNCHER_LINE_PATTERN.test(rest[0].trim())) {
		rest.shift();
	}
	return [lines[0], `Launcher: ${launcher}`, ...rest].join("\n");
}

function normalizeLetters(text: string): string {
	return text
		.normalize("NFKD")
		.replace(/\p{M}+/gu, "")
		.replace(IGNORABLE_PATTERN, "")
		.replace(/[^a-zA-Z0-9]+/g, "")
		.toLowerCase();
}

const USER_TYPED_SIGNATURE = normalizeLetters(USER_TYPED_PREFIX);

export function claimsUser(text: string): boolean {
	return normalizeLetters(text).includes(USER_TYPED_SIGNATURE);
}

export function stripMarkdown(text: string): string {
	return text
		.replace(/```[\s\S]*?```/g, " ")
		.replace(/`([^`]+)`/g, "$1")
		.replace(/\*\*([^*]+)\*\*/g, "$1")
		.replace(/\*([^*]+)\*/g, "$1")
		.replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
		.replace(/^#{1,6}\s+/gm, "")
		.replace(/^[-*]\s+/gm, "")
		.replace(/\s+/g, " ")
		.trim();
}

export function firstSentence(text: string): string {
	const firstLine = text
		.split("\n")
		.map((line) => line.trim())
		.find((line) => line.length > 0);
	if (!firstLine) {
		return "";
	}
	const cleaned = stripMarkdown(firstLine);
	const boundary = /^(.+?[.!?])(?:\s|$)/.exec(cleaned);
	const sentence = boundary ? boundary[1] : cleaned;
	if (sentence.length <= MAX_HEADLINE_LEN) {
		return sentence;
	}
	return `${sentence.slice(0, MAX_HEADLINE_LEN - 1).trimEnd()}…`;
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

export function extractPrUrls(text: string): string[] {
	const found: string[] = [];
	const seen = new Set<string>();
	PR_URL_PATTERN.lastIndex = 0;
	let match = PR_URL_PATTERN.exec(text);
	while (match !== null) {
		const url = `https://github.com/${match[1]}/${match[2]}/pull/${match[3]}`;
		if (!seen.has(url)) {
			seen.add(url);
			found.push(url);
		}
		match = PR_URL_PATTERN.exec(text);
	}
	return found;
}

export function parsePrUrl(url: string): { repo: string; number: number; url: string } | undefined {
	const match = /https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/pull\/(\d+)/.exec(url);
	if (!match) {
		return undefined;
	}
	return {
		repo: `${match[1]}/${match[2]}`,
		number: Number(match[3]),
		url: `https://github.com/${match[1]}/${match[2]}/pull/${match[3]}`,
	};
}

export function countBucketForTool(toolName: string): string {
	switch (toolName) {
		case "read_file":
		case "read_resource":
			return "read";
		case "edit_file":
		case "write_file":
			return "edit";
		case "run_command":
			return "cmd";
		case "search_web":
			return "search";
		case "invoke_subagent":
		case "send_message":
		case "manage_subagents":
			return "agent";
		case "call_mcp_tool":
		case "list_resources":
			return "mcp";
		default:
			return "tool";
	}
}

export function describeToolAction(toolName: string, args: Record<string, unknown>): string {
	if (toolName === "read_file" && typeof args.Path === "string") {
		return `reading ${path.basename(args.Path)}`;
	}
	if ((toolName === "edit_file" || toolName === "write_file") && typeof args.Path === "string") {
		return `editing ${path.basename(args.Path)}`;
	}
	if (toolName === "run_command") {
		if (typeof args.toolSummary === "string" && args.toolSummary.trim()) {
			return args.toolSummary.trim().toLowerCase();
		}
		return "running command";
	}
	if (toolName === "call_mcp_tool" && typeof args.ToolName === "string") {
		return `calling ${args.ToolName}`;
	}
	if (toolName === "invoke_subagent" && typeof args.Role === "string") {
		return `starting ${args.Role}`;
	}
	if (toolName === "send_message") {
		return "sending message";
	}
	return toolName.replaceAll("_", " ");
}

export function formatActionCounts(counts: Record<string, number>): string {
	const parts: string[] = [];
	const order: Array<[string, string, string]> = [
		["read", "read", "reads"],
		["edit", "edit", "edits"],
		["cmd", "cmd", "cmds"],
		["search", "search", "searches"],
		["agent", "agent", "agents"],
		["mcp", "mcp", "mcp"],
		["tool", "tool", "tools"],
	];
	for (const [key, singular, plural] of order) {
		const count = counts[key] ?? 0;
		if (count > 0) {
			parts.push(`${count} ${count === 1 ? singular : plural}`);
		}
	}
	return parts.join(", ");
}

export function formatAge(elapsedMs: number): string {
	const seconds = Math.max(0, Math.floor(elapsedMs / 1000));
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
	if (tokens >= 1_000_000) {
		return `${(tokens / 1_000_000).toFixed(1)}M`;
	}
	if (tokens >= 1_000) {
		return `${Math.round(tokens / 1_000)}k`;
	}
	return String(tokens);
}

export function activeSubforkCount(state: BoardState, parentId: string): number {
	return state.forks.filter(
		(fork) => !fork.closed && fork.parentConversationId === parentId && fork.isWorking,
	).length;
}

export function topLevelForks(state: BoardState): ForkRow[] {
	const openIds = new Set(state.forks.filter((f) => !f.closed).map((f) => f.conversationId));
	return state.forks.filter(
		(fork) => !fork.closed && (!fork.parentConversationId || !openIds.has(fork.parentConversationId)),
	);
}

export function childForks(state: BoardState, parentId: string): ForkRow[] {
	return state.forks.filter((fork) => !fork.closed && fork.parentConversationId === parentId);
}

export function hasActiveWatch(row: ForkRow, watches: RawWatch[]): boolean {
	return watches.some(
		(watch) =>
			watch.state === "watching" &&
			(watch.agent_id === row.conversationId || watch.agent_id === row.keyName),
	);
}

export function effectiveStatus(
	row: ForkRow,
	state: BoardState,
	watches: RawWatch[] = [],
): ForkStatus {
	if (row.isInterrupted) {
		return "stopped";
	}
	if (row.isFailed) {
		return "failed";
	}
	if (row.isWorking) {
		return "working";
	}
	const isTopLevel = !row.parentConversationId;
	if (isTopLevel && (row.stated?.needs === "answer" || row.stated?.needs === "unblock")) {
		return "needs you";
	}
	const waitingOnSubs = activeSubforkCount(state, row.conversationId) > 0;
	const watching = hasActiveWatch(row, watches);
	if (isTopLevel && row.isAssumed && !waitingOnSubs && !watching) {
		return "needs you";
	}
	if (waitingOnSubs || watching) {
		return "waiting";
	}
	return "idle";
}

export function needsYou(
	row: ForkRow,
	state: BoardState,
	watches: RawWatch[] = [],
): boolean {
	const status = effectiveStatus(row, state, watches);
	return status === "needs you" || status === "failed";
}

export function stateWord(
	row: ForkRow,
	state: BoardState,
	watches: RawWatch[] = [],
	checklistLeft?: { left: number; failed: number; total: number },
): string {
	const status = effectiveStatus(row, state, watches);
	const hasOpenTest = Boolean(row.testNote) || Boolean(checklistLeft && checklistLeft.left > 0);
	if (status === "needs you") {
		if (row.stated?.needs === "unblock") {
			return "needs you";
		}
		return hasOpenTest && Boolean(row.testNote) && !(checklistLeft && checklistLeft.left > 0)
			? "needs you (test)"
			: "needs you";
	}
	if (status === "failed") {
		return "failed";
	}
	if (status === "stopped") {
		return "stopped";
	}
	if (status === "working") {
		return "working";
	}
	const activeSubs = activeSubforkCount(state, row.conversationId);
	if (activeSubs > 0) {
		return `waits on ${activeSubs}`;
	}
	if (status === "waiting") {
		const watched = watches.find(
			(watch) =>
				watch.state === "watching" &&
				(watch.agent_id === row.conversationId || watch.agent_id === row.keyName),
		);
		const parsed = watched?.pull_request ? parsePrUrl(watched.pull_request) : undefined;
		return parsed ? `waiting #${parsed.number}` : "waiting";
	}
	return "idle";
}

export function describeForkStateForModel(
	row: ForkRow,
	state: BoardState,
	watches: RawWatch[] = [],
): string {
	if (row.closed) {
		return "done";
	}
	if (row.isInterrupted) {
		return "stopped by a restart";
	}
	if (row.isWorking) {
		return "working";
	}
	if (needsYou(row, state, watches)) {
		return "needs the user";
	}
	if (activeSubforkCount(state, row.conversationId) > 0 || hasActiveWatch(row, watches)) {
		return "waiting on its pull request";
	}
	return "idle";
}

export function parseStateLooks(raw: string | undefined): Map<string, StateLook> {
	const looks = new Map<string, StateLook>();
	if (!raw) {
		return looks;
	}
	try {
		const parsed = JSON.parse(raw) as unknown;
		if (!Array.isArray(parsed)) {
			return looks;
		}
		for (const item of parsed) {
			if (
				typeof item === "object" &&
				item !== null &&
				typeof (item as StateLook).state === "string" &&
				typeof (item as StateLook).color === "string"
			) {
				looks.set((item as StateLook).state, {
					state: (item as StateLook).state,
					color: (item as StateLook).color,
					bold: Boolean((item as StateLook).bold),
				});
			}
		}
	} catch {
		return looks;
	}
	return looks;
}

export function stripConventionalLead(title: string | undefined): string {
	return (title ?? "").trim().replace(CONVENTIONAL_LEAD_PATTERN, "");
}

export function sessionLineOfBody(body: unknown): string | undefined {
	if (typeof body !== "string") {
		return undefined;
	}
	const lastLine = body.trim().split(/\r?\n/).pop()?.trim() ?? "";
	return SESSION_LINE_PATTERN.exec(lastLine)?.[1];
}

function checkRollupResult(row: Record<string, unknown>): "pass" | "fail" | "running" | "skipped" {
	const state = typeof row.state === "string" ? row.state.toUpperCase() : "";
	const status = typeof row.status === "string" ? row.status.toUpperCase() : "";
	const conclusion = typeof row.conclusion === "string" ? row.conclusion.toUpperCase() : "";
	const outcome = conclusion || state;
	if (outcome === "SKIPPED" || outcome === "NEUTRAL") {
		return "skipped";
	}
	if (
		outcome === "FAILURE" ||
		outcome === "ERROR" ||
		outcome === "TIMED_OUT" ||
		outcome === "CANCELLED" ||
		outcome === "ACTION_REQUIRED" ||
		outcome === "STARTUP_FAILURE"
	) {
		return "fail";
	}
	if (outcome === "SUCCESS") {
		return "pass";
	}
	if (
		status === "IN_PROGRESS" ||
		status === "QUEUED" ||
		status === "PENDING" ||
		status === "WAITING" ||
		state === "PENDING" ||
		state === "EXPECTED"
	) {
		return "running";
	}
	return "pass";
}

export function openPullKindOf(checksFailed: number, isQueued: boolean, isDraft: boolean): OpenPullKind {
	if (checksFailed > 0) {
		return "failing";
	}
	if (isQueued) {
		return "merging";
	}
	if (isDraft) {
		return "draft";
	}
	return "open";
}

const OPEN_PULL_RANK: Record<OpenPullKind, number> = {
	failing: 0,
	open: 1,
	merging: 2,
	draft: 3,
};

export function parseGhOpenPulls(
	repo: string,
	rawJson: string,
	queuedNumbers: readonly number[] = [],
	linkedByUrl: Record<string, string> = {},
	watchedUrls: ReadonlySet<string> = new Set(),
): OpenPullRow[] {
	let parsed: unknown;
	try {
		parsed = JSON.parse(rawJson);
	} catch {
		return [];
	}
	if (!Array.isArray(parsed)) {
		return [];
	}
	const queued = new Set(queuedNumbers);
	const rows: OpenPullRow[] = [];
	for (const entry of parsed) {
		if (typeof entry !== "object" || entry === null) {
			continue;
		}
		const one = entry as Record<string, unknown>;
		if (typeof one.url !== "string" || typeof one.number !== "number") {
			continue;
		}
		const isDraft = one.isDraft === true;
		const isQueued = queued.has(one.number);
		const rollup = Array.isArray(one.statusCheckRollup)
			? one.statusCheckRollup.filter(
					(item): item is Record<string, unknown> => typeof item === "object" && item !== null,
				)
			: [];
		let checksPassed = 0;
		let checksFailed = 0;
		let checksTotal = 0;
		for (const check of rollup) {
			const name =
				typeof check.name === "string"
					? check.name
					: typeof check.context === "string"
						? check.context
						: "";
			const rawResult = checkRollupResult(check);
			const result = isQueued && name === "merge queue" && rawResult === "fail" ? "running" : rawResult;
			if (result === "skipped") {
				continue;
			}
			checksTotal += 1;
			if (result === "pass") {
				checksPassed += 1;
			} else if (result === "fail") {
				checksFailed += 1;
			}
		}
		const login =
			typeof one.author === "object" && one.author !== null
				? (one.author as Record<string, unknown>).login
				: undefined;
		const author = typeof login === "string" ? login.replace(/^app\//, "") : "";
		const sessionKey = sessionLineOfBody(one.body) ?? linkedByUrl[one.url];
		const kind = openPullKindOf(checksFailed, isQueued, isDraft);
		rows.push({
			url: one.url,
			number: one.number,
			repo,
			title: stripConventionalLead(typeof one.title === "string" ? one.title : ""),
			author,
			sessionKey,
			kind,
			checksPassed,
			checksTotal,
			checksFailed,
			watched: watchedUrls.has(one.url),
			state: isDraft ? "draft" : "open",
		});
	}
	rows.sort((a, b) => OPEN_PULL_RANK[a.kind] - OPEN_PULL_RANK[b.kind] || a.number - b.number);
	return rows;
}

export function reposFromPulls(
	items: readonly BoardItem[],
	linkedPrs: Record<string, string[]>,
): string[] {
	const repos = new Set<string>();
	for (const item of items) {
		for (const pr of item.prs) {
			if (pr.repo) {
				repos.add(pr.repo);
			}
		}
	}
	if (repos.size === 0) {
		for (const urls of Object.values(linkedPrs)) {
			for (const url of urls) {
				const parsed = parsePrUrl(url);
				if (parsed) {
					repos.add(parsed.repo);
				}
			}
		}
	}
	return [...repos];
}

export function parseTranscriptMeta(jsonlText: string): TranscriptMeta {
	const meta: TranscriptMeta = { hasUserInput: false };
	let sawUserBeforeSender = false;
	const lines = jsonlText.split("\n");
	for (const line of lines) {
		const trimmed = line.trim();
		if (!trimmed) {
			continue;
		}
		let entry: Record<string, unknown>;
		try {
			entry = JSON.parse(trimmed) as Record<string, unknown>;
		} catch {
			continue;
		}
		const type = typeof entry.type === "string" ? entry.type : "";
		const content = typeof entry.content === "string" ? entry.content : "";
		if (type === "USER_INPUT") {
			meta.hasUserInput = true;
			if (!meta.senderId) {
				sawUserBeforeSender = true;
			}
		}
		if (type === "SYSTEM_MESSAGE" && !meta.senderId && !sawUserBeforeSender) {
			const senderMatch = SENDER_PATTERN.exec(content);
			if (senderMatch) {
				meta.senderId = senderMatch[1];
				meta.lastSystemPromptText = content;
			}
		}
		if (type === "PLANNER_RESPONSE") {
			if (typeof entry.model === "string" && entry.model.trim()) {
				meta.model = entry.model.trim();
			}
			if (typeof entry.input_tokens === "number") {
				meta.inputTokens = entry.input_tokens;
			}
			if (typeof entry.cache_read_tokens === "number") {
				meta.cacheReadTokens = entry.cache_read_tokens;
			}
			if (typeof entry.output_tokens === "number") {
				meta.outputTokens = entry.output_tokens;
			}
			if (content.trim()) {
				meta.lastAssistantText = content;
			}
		}
	}
	return meta;
}

export function readTranscriptMeta(transcriptPath: string | undefined): TranscriptMeta {
	if (!transcriptPath) {
		return { hasUserInput: false };
	}
	try {
		return parseTranscriptMeta(fs.readFileSync(transcriptPath, "utf8"));
	} catch {
		return { hasUserInput: false };
	}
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

export function readPrsDir(prsDir: string | undefined): Record<string, string[]> {
	const result: Record<string, string[]> = {};
	if (!prsDir || !fs.existsSync(prsDir)) {
		return result;
	}
	let entries: string[];
	try {
		entries = fs.readdirSync(prsDir).filter((name) => LINKED_KEY_PATTERN.test(name));
	} catch {
		return result;
	}
	for (const name of entries) {
		const match = LINKED_KEY_PATTERN.exec(name);
		if (!match) {
			continue;
		}
		const key = match[1];
		try {
			const parsed = JSON.parse(fs.readFileSync(path.join(prsDir, name), "utf8")) as unknown;
			if (Array.isArray(parsed)) {
				result[key] = parsed.filter((url): url is string => typeof url === "string");
			}
		} catch {}
	}
	return result;
}

export function readWatchesDir(watchesDir: string | undefined): RawWatch[] {
	if (!watchesDir || !fs.existsSync(watchesDir)) {
		return [];
	}
	let entries: string[];
	try {
		entries = fs.readdirSync(watchesDir).filter((name) => name.endsWith(".json"));
	} catch {
		return [];
	}
	const watches: RawWatch[] = [];
	for (const name of entries) {
		try {
			const parsed = JSON.parse(
				fs.readFileSync(path.join(watchesDir, name), "utf8"),
			) as RawWatch;
			if (parsed && typeof parsed.id === "string" && typeof parsed.agent_id === "string") {
				watches.push(parsed);
			}
		} catch {}
	}
	return watches;
}

export function computeChecklistProgress(
	stored: StoredPage | undefined,
): { left: number; failed: number; total: number } | undefined {
	if (!stored?.page?.blocks) {
		return undefined;
	}
	const answers = new Map<string, PageAnswer>();
	for (const answer of stored.answers ?? []) {
		const key = answer.item;
		if (typeof key === "string") {
			answers.set(key, answer);
		}
	}
	let total = 0;
	let left = 0;
	let failed = 0;
	for (const block of stored.page.blocks) {
		if (block.kind !== "checklist" || !Array.isArray(block.items)) {
			continue;
		}
		for (const item of block.items) {
			total += 1;
			const id = item.id ?? "";
			const answer = answers.get(id);
			if (!answer) {
				left += 1;
			} else if (answer.verdict === "fail") {
				failed += 1;
			}
		}
	}
	if (total === 0) {
		return undefined;
	}
	return { left, failed, total };
}

function statusOrder(status: ForkStatus): number {
	switch (status) {
		case "needs you":
		case "failed":
			return 0;
		case "stopped":
			return 1;
		case "working":
			return 2;
		case "waiting":
			return 3;
		case "idle":
			return 4;
	}
}

function isSwitchboardOwnSession(session: RawSession): boolean {
	if (session.key === "switchboard") {
		return true;
	}
	const title = (session.title ?? "").trim().toLowerCase();
	return title === "switchboard" || title === "board";
}

function buildPrRows(
	urls: string[],
	ownerKey: string,
	watches: RawWatch[],
): ForkPr[] {
	const result: ForkPr[] = [];
	const seen = new Set<string>();
	for (const url of urls) {
		const parsed = parsePrUrl(url);
		if (!parsed || seen.has(parsed.url)) {
			continue;
		}
		seen.add(parsed.url);
		const watch = watches.find(
			(one) =>
				one.pull_request === parsed.url &&
				(one.agent_id === ownerKey || one.state === "watching"),
		);
		const merged = Boolean(watch?.merge_commit);
		result.push({
			url: parsed.url,
			number: parsed.number,
			repo: parsed.repo,
			state: merged ? "merged" : "open",
			watched: watch?.state === "watching",
			mergeCommit: watch?.merge_commit,
			ownerKey,
		});
	}
	return result;
}

export function buildBoardItems(
	board: BoardState,
	sessions: RawSession[],
	records: RawRecord[],
	pages: StoredPage[],
	linkedPrs: Record<string, string[]> = {},
	watches: RawWatch[] = [],
	ghOpenPulls: OpenPullRow[] = [],
): { items: BoardItem[]; openPulls: OpenPullRow[] } {
	const pageByOwner = new Map<string, StoredPage>();
	for (const stored of pages) {
		const owner = stored.page.owner?.trim();
		if (owner && !pageByOwner.has(owner)) {
			pageByOwner.set(owner, stored);
		}
	}

	const toForkItem = (row: ForkRow): BoardItem => {
		const page = pageByOwner.get(row.keyName);
		const checklistLeft = computeChecklistProgress(page);
		const status = effectiveStatus(row, board, watches);
		const subs = childForks(board, row.conversationId).map(toForkItem);
		const prUrls = [...row.prs, ...(linkedPrs[row.keyName] ?? [])];
		for (const sub of subs) {
			for (const pr of sub.prs) {
				prUrls.push(pr.url);
			}
		}
		for (const watch of watches) {
			if (watch.pull_request && (watch.agent_id === row.conversationId || watch.agent_id === row.keyName)) {
				prUrls.push(watch.pull_request);
			}
		}
		const tokens =
			(row.inputTokens ?? 0) + (row.cacheReadTokens ?? 0) + (row.outputTokens ?? 0);
		return {
			id: row.conversationId,
			name: row.keyName,
			friendly: row.friendly,
			headline: row.headline || row.friendly || row.keyName,
			cwd: row.project,
			status,
			stateLabel: stateWord(row, board, watches, checklistLeft),
			needsUser: needsYou(row, board, watches),
			testNote: row.testNote,
			ask: row.stated?.ask,
			recommend: row.stated?.recommend,
			workingOn: row.task?.workingOn,
			doneWhen: row.task?.doneWhen,
			currentAction: row.currentAction,
			actionCounts: row.actionCounts ?? {},
			prs: buildPrRows(prUrls, row.keyName, watches),
			conversationId: row.conversationId,
			parentConversationId: row.parentConversationId,
			parentKey: row.parentKey,
			tool: "agy",
			model: row.model,
			effort: row.effort,
			tokens: tokens > 0 ? tokens : undefined,
			hasNewReply: row.hasNewReply,
			updatedAtMs: row.updatedAtMs,
			activeSubforks: activeSubforkCount(board, row.conversationId),
			subforks: subs,
			page,
			checklistLeft,
			isFork: true,
		};
	};

	const items: BoardItem[] = [];
	const seenKeys = new Set<string>();
	const drawnPrUrls = new Set<string>();

	for (const fork of topLevelForks(board)) {
		const item = toForkItem(fork);
		items.push(item);
		seenKeys.add(fork.keyName);
		for (const sub of item.subforks) {
			seenKeys.add(sub.name);
		}
		for (const pr of item.prs) {
			drawnPrUrls.add(pr.url);
		}
	}

	for (const session of sessions) {
		if (isSwitchboardOwnSession(session)) {
			continue;
		}
		const name =
			session.key?.trim() ||
			session.display_name?.trim() ||
			session.title?.trim() ||
			session.tool;
		if (seenKeys.has(name)) {
			continue;
		}
		seenKeys.add(name);
		const page = pageByOwner.get(name);
		const checklistLeft = computeChecklistProgress(page);
		const status: ForkStatus = session.activity ? "working" : "idle";
		const prUrls = [...(session.prs ?? []), ...(linkedPrs[name] ?? [])];
		const prs = buildPrRows(prUrls, name, watches);
		for (const pr of prs) {
			drawnPrUrls.add(pr.url);
		}
		items.push({
			id: session.session,
			name,
			friendly: session.title?.trim() || name,
			headline: session.title?.trim() || name,
			cwd: session.cwd ?? "",
			status,
			stateLabel: status === "working" ? "working" : "idle",
			needsUser: false,
			actionCounts: {},
			prs,
			sessionToken: session.session,
			tool: session.tool,
			updatedAtMs: Date.now(),
			activeSubforks: 0,
			subforks: [],
			page,
			checklistLeft,
			isFork: false,
		});
	}

	const sortedRecords = [...records].sort((a, b) => (b.created_ms ?? 0) - (a.created_ms ?? 0));
	let openRecordCount = 0;
	for (const record of sortedRecords) {
		const key = record.key.trim();
		if (!key || key === "switchboard" || record.done || seenKeys.has(key)) {
			continue;
		}
		const page = pageByOwner.get(key);
		if (!page) {
			continue;
		}
		if (openRecordCount >= MAX_OPEN_RECORDS) {
			break;
		}
		openRecordCount += 1;
		seenKeys.add(key);
		const checklistLeft = computeChecklistProgress(page);
		const prs = buildPrRows(linkedPrs[key] ?? [], key, watches);
		for (const pr of prs) {
			drawnPrUrls.add(pr.url);
		}
		items.push({
			id: `record:${key}`,
			name: key,
			friendly: record.friendly?.trim() || key,
			headline: record.friendly?.trim() || key,
			cwd: record.cwd ?? "",
			status: "idle",
			stateLabel: "idle",
			needsUser: false,
			actionCounts: {},
			prs,
			updatedAtMs: record.created_ms ?? 0,
			activeSubforks: 0,
			subforks: [],
			page,
			checklistLeft,
			isFork: false,
		});
	}

	items.sort((a, b) => {
		const diff = statusOrder(a.status) - statusOrder(b.status);
		if (diff !== 0) {
			return diff;
		}
		if (a.isFork !== b.isFork) {
			return a.isFork ? -1 : 1;
		}
		return a.name.localeCompare(b.name);
	});

	const openPulls: OpenPullRow[] = [];
	const seenOpenPulls = new Set<string>();
	for (const pull of ghOpenPulls) {
		if (drawnPrUrls.has(pull.url) || seenOpenPulls.has(pull.url)) {
			continue;
		}
		seenOpenPulls.add(pull.url);
		openPulls.push(pull);
	}
	openPulls.sort((a, b) => OPEN_PULL_RANK[a.kind] - OPEN_PULL_RANK[b.kind] || a.number - b.number);

	return { items, openPulls };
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

export function boardPath(switchboardDir: string): string {
	return path.join(switchboardDir, BOARD_FILE);
}

export function loadBoard(switchboardDir: string): BoardState {
	const filePath = boardPath(switchboardDir);
	try {
		const raw = fs.readFileSync(filePath, "utf8");
		const parsed = JSON.parse(raw) as Partial<BoardState>;
		return {
			version: 1,
			launchId: typeof parsed.launchId === "string" ? parsed.launchId : undefined,
			switchboardConversationId:
				typeof parsed.switchboardConversationId === "string"
					? parsed.switchboardConversationId
					: undefined,
			writingToKey: typeof parsed.writingToKey === "string" ? parsed.writingToKey : undefined,
			newForksAccount:
				typeof parsed.newForksAccount === "string" ? parsed.newForksAccount : undefined,
			forks: Array.isArray(parsed.forks) ? parsed.forks : [],
			pendingSpawns: Array.isArray(parsed.pendingSpawns) ? parsed.pendingSpawns : [],
			handoffs: Array.isArray(parsed.handoffs) ? parsed.handoffs : [],
			unannouncedReports: Array.isArray(parsed.unannouncedReports)
				? parsed.unannouncedReports
				: [],
			pendingAnswers: Array.isArray(parsed.pendingAnswers) ? parsed.pendingAnswers : [],
			updatedAtMs: typeof parsed.updatedAtMs === "number" ? parsed.updatedAtMs : Date.now(),
		};
	} catch {
		return emptyBoard();
	}
}

export function saveBoardAtomic(switchboardDir: string, state: BoardState): void {
	fs.mkdirSync(switchboardDir, { recursive: true });
	const dest = boardPath(switchboardDir);
	const tmp = `${dest}.${process.pid}.${crypto.randomBytes(4).toString("hex")}.tmp`;
	const next: BoardState = { ...state, updatedAtMs: Date.now() };
	fs.writeFileSync(tmp, `${JSON.stringify(next, null, 2)}\n`, "utf8");
	fs.renameSync(tmp, dest);
}

function sleepSync(ms: number): void {
	const buffer = new SharedArrayBuffer(4);
	Atomics.wait(new Int32Array(buffer), 0, 0, ms);
}

function acquireLock(lockPath: string): (() => void) | undefined {
	const deadline = Date.now() + LOCK_WAIT_MS;
	while (Date.now() < deadline) {
		try {
			const fd = fs.openSync(lockPath, "wx");
			fs.writeFileSync(fd, `${process.pid}\n`);
			fs.closeSync(fd);
			return () => {
				try {
					fs.unlinkSync(lockPath);
				} catch {}
			};
		} catch (error) {
			const code = (error as NodeJS.ErrnoException)?.code;
			if (code !== "EEXIST") {
				return undefined;
			}
			try {
				const stat = fs.statSync(lockPath);
				if (Date.now() - stat.mtimeMs > LOCK_STALE_MS) {
					fs.unlinkSync(lockPath);
					continue;
				}
			} catch {
				continue;
			}
			sleepSync(LOCK_POLL_MS);
		}
	}
	return undefined;
}

export function updateBoard<T>(switchboardDir: string, mutator: (state: BoardState) => T): T {
	fs.mkdirSync(switchboardDir, { recursive: true });
	const lockPath = path.join(switchboardDir, LOCK_FILE);
	const release = acquireLock(lockPath);
	try {
		const state = loadBoard(switchboardDir);
		const result = mutator(state);
		saveBoardAtomic(switchboardDir, state);
		return result;
	} finally {
		release?.();
	}
}
