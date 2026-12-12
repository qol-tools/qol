export const KEY_LIMIT = 24;
export const SUBFORK_WORD_LIMIT = 12;
export const HANDOFF_PREFIX = "The user typed this to you in the switchboard chat:";
export const PEER_MESSAGE_PREFIX = "[qol session] Message from ";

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
