import { execFileSync } from "node:child_process";
import * as crypto from "node:crypto";
import * as path from "node:path";
import * as readline from "node:readline";
import { fileURLToPath } from "node:url";
import {
	activeSubforkCount,
	type BoardState,
	CLOSED_REASON,
	describeForkStateForModel,
	type ForkRow,
	hasActiveWatch,
	loadBoard,
	type NeedKind,
	parsePrUrl,
	readPrsDir,
	readWatchesDir,
	updateBoard,
	validateKeyName,
} from "./board.ts";

const PROTOCOL_VERSION = "2025-03-26";
const SERVER_NAME = "qol-switchboard";
const SERVER_VERSION = "0.1.0";
const COMMAND_TIMEOUT_MS = 10_000;

export interface McpEnv {
	switchboardDir: string;
	cliSessions?: string;
	prsDir?: string;
	watchesDir?: string;
	nowMs: number;
	runCli?: (args: string[]) => string | null;
}

export interface JsonRpcRequest {
	jsonrpc?: string;
	id?: string | number | null;
	method?: string;
	params?: Record<string, unknown>;
}

export interface ToolResult {
	content: Array<{ type: "text"; text: string }>;
	isError?: boolean;
}

const TOOL_DEFINITIONS = [
	{
		name: "fork_board",
		description: "List open switchboard forks or read the full report and state of one fork.",
		inputSchema: {
			type: "object",
			properties: {
				fork: {
					type: "string",
					description: "Optional fork key-name or conversation id for full report details.",
				},
			},
			additionalProperties: false,
		},
	},
	{
		name: "fork_task",
		description: "Record what this fork is working on and its definition of done on the fork board.",
		inputSchema: {
			type: "object",
			properties: {
				working_on: {
					type: "string",
					description: "One plain sentence naming the bug, feature, or pull request.",
				},
				done_when: {
					type: "string",
					description: "What must be true for the user to call this task finished.",
				},
				as_fork: {
					type: "string",
					description: "Stamped automatically by the switchboard hook.",
				},
			},
			required: ["working_on", "done_when"],
			additionalProperties: false,
		},
	},
	{
		name: "fork_needs",
		description: "State what this fork needs from the user as the last tool call of a turn.",
		inputSchema: {
			type: "object",
			properties: {
				needs: {
					type: "string",
					enum: ["answer", "test", "unblock", "nothing"],
					description: "Whether the user must answer, test by hand, unblock, or nothing.",
				},
				ask: {
					type: "string",
					description: "One sentence saying what the user must do when needs is not nothing.",
				},
				recommend: {
					type: "string",
					description: "Recommended answer in the words the user would send back.",
				},
				test: {
					type: "string",
					description: "Optional one-sentence test description carried alongside answer.",
				},
				as_fork: {
					type: "string",
					description: "Stamped automatically by the switchboard hook.",
				},
			},
			required: ["needs"],
			additionalProperties: false,
		},
	},
	{
		name: "fork_close",
		description: "Close a fork and its sub-forks once the user has explicitly confirmed.",
		inputSchema: {
			type: "object",
			properties: {
				key_name: {
					type: "string",
					description: "Key-name or conversation id of the fork to close.",
				},
				confirmed: {
					type: "boolean",
					description: "Set true only after the user explicitly confirmed closing this fork.",
				},
				as_fork: {
					type: "string",
					description: "Stamped automatically by the switchboard hook.",
				},
			},
			required: ["key_name"],
			additionalProperties: false,
		},
	},
	{
		name: "fork_accounts",
		description: "Show Antigravity home and account status or validate the new-forks account pick.",
		inputSchema: {
			type: "object",
			properties: {
				new_forks: {
					type: "string",
					description: "Optional account name to set for new forks.",
				},
			},
			additionalProperties: false,
		},
	},
	{
		name: "fork_handoff",
		description: "List open top-level forks or hand off an out-of-scope problem to another fork or new topic.",
		inputSchema: {
			type: "object",
			properties: {
				to: {
					type: "string",
					description: "Existing open top-level fork key-name that owns the problem.",
				},
				key_name: {
					type: "string",
					description: "New top-level umbrella key-name (<= 24 chars) when no open fork fits.",
				},
				friendly: {
					type: "string",
					description: "Three to six plain words describing the new fork.",
				},
				project: {
					type: "string",
					description: "Absolute project folder path for the new fork.",
				},
				problem: {
					type: "string",
					description: "What broke, where you saw it, evidence, and what the user asked for.",
				},
				as_fork: {
					type: "string",
					description: "Stamped automatically by the switchboard hook.",
				},
			},
			additionalProperties: false,
		},
	},
	{
		name: "resume_session",
		description: "Resume an earlier fork by key-name or look up a closed session transcript to reopen.",
		inputSchema: {
			type: "object",
			properties: {
				fork: {
					type: "string",
					description: "Existing fork key-name or conversation id to bring back.",
				},
				transcript: {
					type: "string",
					description: "Transcript path of a closed session to resume.",
				},
				cwd: {
					type: "string",
					description: "Project folder for the resumed session.",
				},
				title: {
					type: "string",
					description: "Title of the closed session.",
				},
				key_name: {
					type: "string",
					description: "Key-name for the resumed fork.",
				},
				message: {
					type: "string",
					description: "Optional user words to send after resuming.",
				},
				continue: {
					type: "boolean",
					description: "Whether to continue interrupted work.",
				},
			},
			additionalProperties: false,
		},
	},
];

function defaultSwitchboardDir(): string {
	if (process.env.QOL_SWITCHBOARD_DIR?.trim()) {
		return process.env.QOL_SWITCHBOARD_DIR.trim();
	}
	return path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
}

function defaultRunCli(cliSessions: string | undefined, args: string[]): string | null {
	if (!cliSessions) {
		return null;
	}
	try {
		return execFileSync(cliSessions, args, {
			encoding: "utf8",
			timeout: COMMAND_TIMEOUT_MS,
			stdio: ["ignore", "pipe", "pipe"],
		});
	} catch {
		return null;
	}
}

function okText(text: string): ToolResult {
	return { content: [{ type: "text", text }] };
}

function errText(text: string): ToolResult {
	return { content: [{ type: "text", text }], isError: true };
}

function findFork(state: BoardState, query: string): ForkRow | undefined {
	const trimmed = query.trim();
	return state.forks.find(
		(fork) => fork.keyName === trimmed || fork.conversationId === trimmed,
	);
}

function collectDescendants(state: BoardState, root: ForkRow): ForkRow[] {
	const found: ForkRow[] = [];
	const queue = [root.conversationId];
	const seen = new Set<string>([root.conversationId]);
	while (queue.length > 0) {
		const parentId = queue.shift()!;
		for (const fork of state.forks) {
			if (!fork.closed && fork.parentConversationId === parentId && !seen.has(fork.conversationId)) {
				seen.add(fork.conversationId);
				found.push(fork);
				queue.push(fork.conversationId);
			}
		}
	}
	return found;
}

function formatPrSummary(fork: ForkRow, linkedPrs: Record<string, string[]>, watches: ReturnType<typeof readWatchesDir>): string[] {
	const urls = new Set<string>([...fork.prs, ...(linkedPrs[fork.keyName] ?? [])]);
	for (const watch of watches) {
		if (watch.pull_request && (watch.agent_id === fork.conversationId || watch.agent_id === fork.keyName)) {
			urls.add(watch.pull_request);
		}
	}
	const out: string[] = [];
	for (const url of urls) {
		const parsed = parsePrUrl(url);
		if (!parsed) {
			continue;
		}
		const watch = watches.find((one) => one.pull_request === parsed.url);
		if (watch?.merge_commit) {
			out.push(`#${parsed.number} merged (${watch.merge_commit.slice(0, 7)})`);
		} else if (watch?.state === "watching") {
			out.push(`#${parsed.number} open · CLI Sessions watching`);
		} else {
			out.push(`#${parsed.number} open · no watcher`);
		}
	}
	return out;
}

function handleForkBoard(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const state = loadBoard(env.switchboardDir);
	const linkedPrs = readPrsDir(env.prsDir);
	const watches = readWatchesDir(env.watchesDir);
	const query = typeof args.fork === "string" ? args.fork.trim() : "";

	if (query) {
		const fork = findFork(state, query);
		if (!fork) {
			return errText(`No fork named \`${query}\`.`);
		}
		const detail = {
			key_name: fork.keyName,
			conversation_id: fork.conversationId,
			friendly: fork.friendly,
			state: describeForkStateForModel(fork, state, watches),
			listed_under: fork.parentKey,
			project: fork.project,
			model: fork.model,
			working_on: fork.task?.workingOn,
			done_when: fork.task?.doneWhen,
			ask: fork.stated?.ask,
			recommend: fork.stated?.recommend,
			test: fork.testNote,
			headline: fork.headline,
			report: fork.report,
			pull_requests: formatPrSummary(fork, linkedPrs, watches),
		};
		return okText(JSON.stringify(detail, null, 2));
	}

	const rows = state.forks
		.filter((fork) => !fork.closed)
		.map((fork) => ({
			key_name: fork.keyName,
			conversation_id: fork.conversationId,
			friendly: fork.friendly,
			state: describeForkStateForModel(fork, state, watches),
			listed_under: fork.parentKey,
			test_open: Boolean(fork.testNote),
			ask: fork.stated?.ask,
			working_on: fork.task?.workingOn,
			headline: fork.headline,
			pull_requests: formatPrSummary(fork, linkedPrs, watches),
			active_subforks: activeSubforkCount(state, fork.conversationId),
		}));
	return okText(JSON.stringify({ forks: rows }, null, 2));
}

function handleForkTask(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const callerId = typeof args.as_fork === "string" ? args.as_fork.trim() : "";
	const workingOn = typeof args.working_on === "string" ? args.working_on.trim() : "";
	const doneWhen = typeof args.done_when === "string" ? args.done_when.trim() : "";
	if (!callerId) {
		return errText("fork_task is for forks only.");
	}
	if (!workingOn || !doneWhen) {
		return errText("fork_task requires working_on and done_when.");
	}
	return updateBoard(env.switchboardDir, (state) => {
		const fork = findFork(state, callerId);
		if (!fork) {
			return errText(`No open fork for caller \`${callerId}\`.`);
		}
		fork.task = { workingOn, doneWhen, atMs: env.nowMs };
		fork.updatedAtMs = env.nowMs;
		return okText(`Recorded task for ${fork.keyName}.`);
	});
}

function handleForkNeeds(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const callerId = typeof args.as_fork === "string" ? args.as_fork.trim() : "";
	const needsRaw = typeof args.needs === "string" ? args.needs.trim() : "";
	if (!callerId) {
		return errText("fork_needs is for forks only.");
	}
	if (
		needsRaw !== "answer" &&
		needsRaw !== "test" &&
		needsRaw !== "unblock" &&
		needsRaw !== "nothing"
	) {
		return errText("needs must be one of answer, test, unblock, nothing.");
	}
	const needs = needsRaw as NeedKind;
	const ask = typeof args.ask === "string" ? args.ask.trim() : undefined;
	const recommend = typeof args.recommend === "string" ? args.recommend.trim() : undefined;
	const test = typeof args.test === "string" ? args.test.trim() : undefined;
	if ((needs === "answer" || needs === "test" || needs === "unblock") && !ask) {
		return errText(`fork_needs with needs=${needs} requires ask.`);
	}
	if (needs === "answer" && !recommend) {
		return errText("fork_needs with needs=answer requires recommend.");
	}
	return updateBoard(env.switchboardDir, (state) => {
		const fork = findFork(state, callerId);
		if (!fork) {
			return errText(`No open fork for caller \`${callerId}\`.`);
		}
		const hasStandingAsk =
			fork.stated?.needs === "answer" || fork.stated?.needs === "unblock";
		if (needs === "nothing" && !fork.startedByUser && hasStandingAsk && !fork.holdBackNothing) {
			fork.holdBackNothing = true;
			return errText(
				"A standing ask from an earlier turn stays open on a non-user turn. Call fork_needs with nothing a second time only if that ask is genuinely resolved.",
			);
		}
		fork.statedThisTurn = true;
		fork.isAssumed = false;
		fork.holdBackNothing = false;
		if (needs === "test") {
			fork.testNote = ask;
			fork.stated = { needs: "test", ask, atMs: env.nowMs };
		} else if (needs === "answer") {
			fork.testNote = test || undefined;
			fork.stated = { needs: "answer", ask, recommend, test: test || undefined, atMs: env.nowMs };
		} else if (needs === "unblock") {
			fork.testNote = undefined;
			fork.stated = { needs: "unblock", ask, atMs: env.nowMs };
		} else {
			fork.stated = { needs: "nothing", atMs: env.nowMs };
		}
		fork.updatedAtMs = env.nowMs;
		return okText(`Recorded needs=${needs} for ${fork.keyName}.`);
	});
}

function handleForkClose(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const keyName = typeof args.key_name === "string" ? args.key_name.trim() : "";
	const confirmed = args.confirmed === true;
	const callerId = typeof args.as_fork === "string" ? args.as_fork.trim() : "";
	if (!keyName) {
		return errText("fork_close requires key_name.");
	}
	const runCli = env.runCli ?? ((cliArgs: string[]) => defaultRunCli(env.cliSessions, cliArgs));
	const watches = readWatchesDir(env.watchesDir);

	return updateBoard(env.switchboardDir, (state) => {
		const target = findFork(state, keyName);
		if (!target) {
			return errText(`No fork named \`${keyName}\`.`);
		}
		if (target.closed) {
			return okText(`${target.keyName} is already closed.`);
		}
		const descendants = collectDescendants(state, target);
		const all = [target, ...descendants];
		const busy = all
			.filter((one) => one.isWorking || hasActiveWatch(one, watches))
			.map((one) => one.keyName);
		if (!confirmed) {
			const caller = callerId ? findFork(state, callerId)?.keyName ?? callerId : "switchboard";
			const subInfo =
				descendants.length > 0 ? ` and ${descendants.length} sub-fork(s)` : "";
			const busyInfo =
				busy.length > 0 ? ` Still busy or watching a PR: ${busy.join(", ")}.` : "";
			return errText(
				`Confirmation required: ${caller} asked to close ${target.keyName}${subInfo}.${busyInfo} Ask the user to confirm closing ${target.keyName}, and call fork_close again with confirmed: true only after they say yes.`,
			);
		}
		for (const fork of all) {
			fork.closed = true;
			fork.closedReason = CLOSED_REASON;
			fork.isWorking = false;
			fork.updatedAtMs = env.nowMs;
			runCli(["sessions", "record", "done", "--key", fork.keyName, "--reason", CLOSED_REASON]);
		}
		return okText(`Closed ${target.keyName}${descendants.length > 0 ? ` and ${descendants.length} sub-fork(s)` : ""}.`);
	});
}

function handleForkAccounts(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const runCli = env.runCli ?? ((cliArgs: string[]) => defaultRunCli(env.cliSessions, cliArgs));
	const newForks = typeof args.new_forks === "string" ? args.new_forks.trim() : "";
	const cliArgs = newForks
		? ["sessions", "switchboard", "hook", "new-forks-account", newForks]
		: ["sessions", "switchboard", "hook", "accounts"];
	const output = runCli(cliArgs);
	if (output === null) {
		return errText(
			newForks
				? `Could not set new-forks account to \`${newForks}\`.`
				: "Could not read Antigravity account status.",
		);
	}
	if (newForks) {
		updateBoard(env.switchboardDir, (state) => {
			state.newForksAccount = newForks;
		});
	}
	return okText(output.trim());
}

function handleForkHandoff(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const callerId = typeof args.as_fork === "string" ? args.as_fork.trim() : "";
	const to = typeof args.to === "string" ? args.to.trim() : "";
	const keyName = typeof args.key_name === "string" ? args.key_name.trim() : "";
	const friendly = typeof args.friendly === "string" ? args.friendly.trim() : "";
	const project = typeof args.project === "string" ? args.project.trim() : "";
	const problem = typeof args.problem === "string" ? args.problem.trim() : "";
	const runCli = env.runCli ?? ((cliArgs: string[]) => defaultRunCli(env.cliSessions, cliArgs));

	return updateBoard(env.switchboardDir, (state) => {
		const caller = callerId ? findFork(state, callerId) : undefined;
		if (caller?.parentConversationId) {
			return errText(
				"Only a top-level fork calls fork_handoff. Name the problem in one line of your final message to your parent fork.",
			);
		}
		if (!to && !keyName) {
			const openTop = state.forks
				.filter((fork) => !fork.closed && !fork.parentConversationId)
				.map((fork) => ({
					key_name: fork.keyName,
					friendly: fork.friendly,
					working_on: fork.task?.workingOn,
					project: fork.project,
				}));
			return okText(JSON.stringify({ open_forks: openTop }, null, 2));
		}
		if (!problem) {
			return errText("fork_handoff requires problem.");
		}
		if (to) {
			const target = findFork(state, to);
			if (!target || target.closed) {
				return errText(`No open fork named \`${to}\`.`);
			}
			const fromKey = caller?.keyName ?? "switchboard";
			state.handoffs.push({
				id: crypto.randomUUID(),
				fromKey,
				toKey: target.keyName,
				problem,
				createdAtMs: env.nowMs,
			});
			return okText(
				`Handed off to ${target.keyName}. Send the problem with session_send to \`${target.keyName}\` (never as the user's words).`,
			);
		}
		const keyErr = validateKeyName(keyName);
		if (keyErr) {
			return errText(keyErr);
		}
		if (!friendly || !project) {
			return errText("Creating a new hand-off fork requires key_name, friendly, project, and problem.");
		}
		const claimedRaw = runCli([
			"sessions",
			"record",
			"claim",
			"--description",
			`${keyName}: ${friendly}`,
			"--cwd",
			project,
		]);
		let claimedKey = keyName;
		if (claimedRaw) {
			try {
				const parsed = JSON.parse(claimedRaw) as { key?: unknown; error?: unknown };
				if (typeof parsed.error === "string") {
					return errText(parsed.error);
				}
				if (typeof parsed.key === "string") {
					claimedKey = parsed.key;
				}
			} catch {}
		}
		state.handoffs.push({
			id: crypto.randomUUID(),
			fromKey: caller?.keyName ?? "switchboard",
			keyName: claimedKey,
			friendly,
			project,
			problem,
			createdAtMs: env.nowMs,
		});
		state.unannouncedReports.push({
			keyName: claimedKey,
			headline: `Hand-off queued from ${caller?.keyName ?? "switchboard"}: ${friendly}`,
			atMs: env.nowMs,
		});
		return okText(`Queued hand-off fork \`${claimedKey}\` (${project}).`);
	});
}

function handleResumeSession(args: Record<string, unknown>, env: McpEnv): ToolResult {
	const forkQuery = typeof args.fork === "string" ? args.fork.trim() : "";
	const transcript = typeof args.transcript === "string" ? args.transcript.trim() : "";
	const cwd = typeof args.cwd === "string" ? args.cwd.trim() : "";
	const runCli = env.runCli ?? ((cliArgs: string[]) => defaultRunCli(env.cliSessions, cliArgs));

	if (forkQuery) {
		return updateBoard(env.switchboardDir, (state) => {
			const fork = findFork(state, forkQuery);
			if (!fork) {
				return errText(`No fork named \`${forkQuery}\` on the Antigravity board.`);
			}
			fork.closed = false;
			fork.closedReason = undefined;
			fork.isInterrupted = false;
			fork.isFailed = false;
			fork.updatedAtMs = env.nowMs;
			runCli(["sessions", "record", "resume", "--key", fork.keyName]);
			return okText(
				JSON.stringify(
					{
						key_name: fork.keyName,
						conversation_id: fork.conversationId,
						project: fork.project,
						resume_command: `agy --conversation ${fork.conversationId}`,
					},
					null,
					2,
				),
			);
		});
	}

	if (transcript && cwd) {
		return okText(
			`Antigravity cannot adopt foreign JSONL transcripts inline; call session_reopen with its external_id to reopen it in a terminal tab.`,
		);
	}

	return errText("resume_session requires fork or transcript and cwd.");
}

export function handleToolCall(
	name: string,
	args: Record<string, unknown>,
	env: McpEnv,
): ToolResult {
	switch (name) {
		case "fork_board":
			return handleForkBoard(args, env);
		case "fork_task":
			return handleForkTask(args, env);
		case "fork_needs":
			return handleForkNeeds(args, env);
		case "fork_close":
			return handleForkClose(args, env);
		case "fork_accounts":
			return handleForkAccounts(args, env);
		case "fork_handoff":
			return handleForkHandoff(args, env);
		case "resume_session":
			return handleResumeSession(args, env);
		default:
			return errText(`Unknown tool \`${name}\`.`);
	}
}

export function handleJsonRpc(
	req: JsonRpcRequest,
	env: McpEnv,
): Record<string, unknown> | null {
	const id = req.id;
	const method = req.method ?? "";

	if (method === "notifications/initialized" || method.startsWith("notifications/")) {
		return null;
	}
	if (method === "initialize") {
		return {
			jsonrpc: "2.0",
			id,
			result: {
				protocolVersion: PROTOCOL_VERSION,
				capabilities: { tools: {} },
				serverInfo: { name: SERVER_NAME, version: SERVER_VERSION },
			},
		};
	}
	if (method === "ping") {
		return { jsonrpc: "2.0", id, result: {} };
	}
	if (method === "tools/list") {
		return {
			jsonrpc: "2.0",
			id,
			result: { tools: TOOL_DEFINITIONS },
		};
	}
	if (method === "tools/call") {
		const params = req.params ?? {};
		const name = typeof params.name === "string" ? params.name : "";
		const args =
			params.arguments && typeof params.arguments === "object" && !Array.isArray(params.arguments)
				? (params.arguments as Record<string, unknown>)
				: {};
		const result = handleToolCall(name, args, env);
		return {
			jsonrpc: "2.0",
			id,
			result,
		};
	}
	return {
		jsonrpc: "2.0",
		id,
		error: { code: -32601, message: `Method not found: ${method}` },
	};
}

function main(): void {
	const env: McpEnv = {
		switchboardDir: defaultSwitchboardDir(),
		cliSessions: process.env.QOL_CLI_SESSIONS || undefined,
		prsDir: process.env.QOL_SWITCHBOARD_PRS || undefined,
		watchesDir: process.env.QOL_SWITCHBOARD_WATCHES || undefined,
		nowMs: Date.now(),
	};
	const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
	rl.on("line", (line) => {
		const trimmed = line.trim();
		if (!trimmed) {
			return;
		}
		let req: JsonRpcRequest;
		try {
			req = JSON.parse(trimmed) as JsonRpcRequest;
		} catch {
			process.stdout.write(
				`${JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } })}\n`,
			);
			return;
		}
		const response = handleJsonRpc(req, { ...env, nowMs: Date.now() });
		if (response !== null) {
			process.stdout.write(`${JSON.stringify(response)}\n`);
		}
	});
}

const isMain =
	typeof process.argv[1] === "string" &&
	path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isMain) {
	main();
}
