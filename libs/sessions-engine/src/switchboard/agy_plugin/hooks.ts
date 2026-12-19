import { execFileSync } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import {
	type BoardState,
	claimsUser,
	countBucketForTool,
	describeToolAction,
	extractPrUrls,
	firstSentence,
	type ForkRow,
	isUuid,
	loadBoard,
	parseModelLine,
	parseProjectLine,
	parseRole,
	readTranscriptMeta,
	type TranscriptMeta,
	updateBoard,
	validateKeyName,
	validateSubforkWord,
	withLauncher,
} from "./board.ts";

const SWITCHBOARD_BLOCKED_TOOLS = new Set([
	"read_file",
	"write_file",
	"edit_file",
	"run_command",
	"search_web",
]);
const FORK_BLOCKED_MCP_TOOLS = new Set([
	"resume_session",
	"fork_accounts",
	"session_fork",
	"session_reopen",
	"session_close",
	"session_remote_control",
]);
const SESSIONS_STAMPED_TOOLS = new Set([
	"session_send",
	"session_inbox",
	"session_board",
	"session_page",
]);
const SWITCHBOARD_STAMPED_TOOLS = new Set([
	"fork_task",
	"fork_needs",
	"fork_handoff",
	"fork_close",
]);
const ALLOWED_SUBAGENT_MODELS = new Set(["inherit", "flash_lite", "flash", "pro"]);
const HELPER_SUBAGENTS = new Set(["research", "image-generator", "conversation-analyzer"]);
const COMMAND_TIMEOUT_MS = 10_000;
const STALE_PENDING_MS = 5 * 60_000;
const UPDATE_INTERVAL_MS = 60_000;
const UPDATE_STAMP_FILE = "agy-update.stamp";
const FORK_TO_FORK_DENY =
	"Forks message only the fork that started them and the forks they started. Use MCP tool session_send on server sessions for other forks or terminal sessions.";
const FORK_USER_CLAIM_DENY =
	"Only the user's own prompt may carry the switchboard user-typed prefix.";
const SWITCHBOARD_DELEGATE_DENY =
	"The switchboard delegates instead of investigating, editing, searching, or running commands directly. Call invoke_subagent with Role `<key-name>: <friendly description>` and Prompt starting with `Project: <absolute project path>`.";
const SWITCHBOARD_PAGE_DENY =
	"session_page is for forks only. Start or message a fork instead.";
const FORK_CROSS_SESSION_DENY =
	"A fork works only on its own task and never resumes, opens, configures, or closes other sessions or accounts.";
const MANAGE_KILL_DENY =
	"Use MCP tool fork_close on server board before killing a fork so its session record and sub-forks are handled cleanly.";

const FORK_ROLE_TEXT = [
	"OVERRIDE: Ignore the switchboard role from GEMINI.md above. You are a fork subagent, not the switchboard.",
	"You own one piece of work end to end in the project folder named on the first line of your task (`Project: <absolute path>`).",
	"Read before editing, verify before claiming, and report failures faithfully. In a qol-tools repository, follow its worktree, PR, and CI rules.",
	"Stay on your own task. To hand off a problem outside your task once the user agrees, call `fork_handoff` on MCP server `board` (`qol-switchboard_board`).",
	"Before your first other tool call on a task, and whenever the task changes, call `fork_task` on MCP server `board` with `working_on` and `done_when`.",
	"In every turn, as your last tool call before your final message, call `fork_needs` on MCP server `board` (`needs`: `answer` | `test` | `unblock` | `nothing`, with `ask` and for `answer` `recommend`; pass `test` alongside `answer` when you wait on a hand test).",
	"Your final message opens with one plain sentence under 80 characters stating what happened or what you need from the user. Put hand-test checklists on the board with `session_page` on server `sessions`.",
	"Never call `resume_session`, `fork_accounts`, `session_fork`, `session_reopen`, `session_close`, or `session_remote_control`. With `send_message`, message only the fork that started you and the forks you started.",
	"When splitting your own task, call `invoke_subagent` with Role `<word>: <friendly description>` (word <= 12 chars) and Prompt starting with `Project: <absolute path>`. A sub-fork reports to you, never directly to the user.",
	"Never close a fork yourself; call `fork_close` on server `board` only when the user asks, and confirm with the user before passing `confirmed: true`.",
].join(" ");

export interface HookPayload {
	conversationId?: string;
	workspacePaths?: string[];
	transcriptPath?: string;
	artifactDirectoryPath?: string;
	modelName?: string;
	lastUserInput?: string;
	hookEventName?: string;
	cwd?: string;
	invocationNum?: number;
	initialNumSteps?: number;
	terminationReason?: string;
	error?: string;
	fullyIdle?: boolean;
	continuationActive?: boolean;
	toolCall?: {
		id?: string;
		name?: string;
		args?: Record<string, unknown>;
	};
}

export interface HookEnv {
	switchboardDir: string;
	cliSessions?: string;
	launchId?: string;
	nowMs: number;
	runCli?: (args: string[]) => string | null;
	readTranscript?: (transcriptPath: string | undefined) => TranscriptMeta;
}

export type HookOutput = Record<string, unknown>;

export function defaultSwitchboardDir(): string {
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

function isMcpSchemaRead(filePath: string | undefined): boolean {
	if (!filePath) {
		return false;
	}
	const normalized = filePath.replaceAll("\\", "/");
	return /\/\.gemini\/[^/]+\/mcp\/[^/]+\/[^/]+\.(json|md)$/i.test(normalized);
}

function isClaimedSubagent(meta: TranscriptMeta): boolean {
	return Boolean(meta.senderId);
}

function ensureSwitchboardClaimed(state: BoardState, conversationId: string, env: HookEnv, meta: TranscriptMeta): boolean {
	if (isClaimedSubagent(meta)) {
		return false;
	}
	if (state.forks.some((fork) => fork.conversationId === conversationId)) {
		return false;
	}
	if (!state.switchboardConversationId) {
		state.switchboardConversationId = conversationId;
		state.launchId = env.launchId;
		return true;
	}
	if (env.launchId && state.launchId !== env.launchId) {
		state.switchboardConversationId = conversationId;
		state.launchId = env.launchId;
		return true;
	}
	if (meta.hasUserInput && state.switchboardConversationId !== conversationId) {
		state.switchboardConversationId = conversationId;
		state.launchId = env.launchId ?? state.launchId;
		return true;
	}
	return state.switchboardConversationId === conversationId;
}

function isSwitchboard(state: BoardState, conversationId: string | undefined, meta: TranscriptMeta): boolean {
	if (!conversationId) {
		return false;
	}
	if (isClaimedSubagent(meta)) {
		return false;
	}
	if (state.forks.some((fork) => fork.conversationId === conversationId)) {
		return false;
	}
	return state.switchboardConversationId === conversationId;
}

function findOrRegisterFork(
	state: BoardState,
	conversationId: string,
	payload: HookPayload,
	meta: TranscriptMeta,
	env: HookEnv,
	runCli: (args: string[]) => string | null,
): ForkRow | undefined {
	const existing = state.forks.find((fork) => fork.conversationId === conversationId);
	if (existing) {
		if (payload.transcriptPath && !existing.transcriptPath) {
			existing.transcriptPath = payload.transcriptPath;
		}
		if (meta.model) {
			existing.model = meta.model;
		}
		if (!existing.recordLinked && payload.transcriptPath) {
			const linked = runCli([
				"sessions",
				"record",
				"part",
				"--key",
				existing.keyName,
				"--agent-id",
				conversationId,
				"--transcript",
				payload.transcriptPath,
			]);
			if (linked !== null) {
				existing.recordLinked = true;
			}
		}
		return existing;
	}
	if (!meta.senderId) {
		return undefined;
	}
	state.pendingSpawns = state.pendingSpawns.filter(
		(pending) => env.nowMs - pending.createdAtMs <= STALE_PENDING_MS,
	);
	const bodyText = meta.lastSystemPromptText ?? "";
	let matchIndex = state.pendingSpawns.findIndex(
		(pending) =>
			pending.parentConversationId === meta.senderId &&
			pending.promptSnippet.length > 0 &&
			bodyText.includes(pending.promptSnippet),
	);
	if (matchIndex === -1) {
		matchIndex = state.pendingSpawns.findIndex(
			(pending) => pending.parentConversationId === meta.senderId,
		);
	}
	if (matchIndex === -1) {
		return undefined;
	}
	const [pending] = state.pendingSpawns.splice(matchIndex, 1);
	const row: ForkRow = {
		conversationId,
		keyName: pending.keyName,
		friendly: pending.friendly,
		project: pending.project,
		parentConversationId:
			pending.parentConversationId !== state.switchboardConversationId
				? pending.parentConversationId
				: undefined,
		parentKey: pending.parentKey,
		model: meta.model ?? pending.model,
		transcriptPath: payload.transcriptPath,
		isWorking: true,
		contextInjected: false,
		recordLinked: false,
		prs: [],
		actionCounts: {},
		startedAtMs: env.nowMs,
		updatedAtMs: env.nowMs,
		turnStartedAtMs: env.nowMs,
	};
	if (payload.transcriptPath) {
		const linked = runCli([
			"sessions",
			"record",
			"part",
			"--key",
			row.keyName,
			"--agent-id",
			conversationId,
			"--transcript",
			payload.transcriptPath,
		]);
		row.recordLinked = linked !== null;
	}
	state.forks.push(row);
	return row;
}

function readForkContext(runCli: (args: string[]) => string | null, project: string): string {
	const raw = runCli(["sessions", "switchboard", "hook", "fork-context", project]);
	if (!raw) {
		return "";
	}
	try {
		const parsed = JSON.parse(raw) as { combined?: unknown };
		return typeof parsed.combined === "string" ? parsed.combined.trim() : "";
	} catch {
		return "";
	}
}

function maybeRunUpdate(env: HookEnv, runCli: (args: string[]) => string | null): void {
	if (!env.cliSessions) {
		return;
	}
	const stampPath = path.join(env.switchboardDir, UPDATE_STAMP_FILE);
	try {
		const stat = fs.statSync(stampPath);
		if (env.nowMs - stat.mtimeMs < UPDATE_INTERVAL_MS) {
			return;
		}
	} catch {}
	try {
		fs.mkdirSync(env.switchboardDir, { recursive: true });
		fs.writeFileSync(stampPath, `${env.nowMs}\n`, "utf8");
	} catch {}
	runCli(["sessions", "switchboard", "update"]);
}

function resolveTargetKey(state: BoardState, recipient: string): ForkRow | undefined {
	const trimmed = recipient.trim();
	return state.forks.find(
		(fork) => !fork.closed && (fork.conversationId === trimmed || fork.keyName === trimmed),
	);
}

function mayForkMessage(state: BoardState, senderId: string, recipient: string): boolean {
	const sender = state.forks.find((fork) => fork.conversationId === senderId);
	if (!sender) {
		return false;
	}
	if (sender.parentConversationId && sender.parentConversationId === recipient) {
		return true;
	}
	if (!sender.parentConversationId && state.switchboardConversationId === recipient) {
		return true;
	}
	return state.forks.some(
		(fork) => fork.conversationId === recipient && fork.parentConversationId === senderId,
	);
}

function claimRecord(
	runCli: (args: string[]) => string | null,
	description: string,
	cwd: string,
	parentKey?: string,
): { key: string; friendly: string; description: string } | { error: string } {
	const args = [
		"sessions",
		"record",
		"claim",
		"--description",
		description,
		"--cwd",
		cwd,
	];
	if (parentKey) {
		args.push("--parent", parentKey);
	}
	const raw = runCli(args);
	if (raw === null) {
		return {
			error: "Could not claim a session record through qol-cli-sessions.",
		};
	}
	try {
		const parsed = JSON.parse(raw) as {
			key?: unknown;
			friendly?: unknown;
			description?: unknown;
			error?: unknown;
		};
		if (typeof parsed.error === "string") {
			return { error: parsed.error };
		}
		if (typeof parsed.key === "string" && typeof parsed.description === "string") {
			return {
				key: parsed.key,
				friendly: typeof parsed.friendly === "string" ? parsed.friendly : "",
				description: parsed.description,
			};
		}
	} catch {}
	return { error: "qol-cli-sessions returned an invalid record claim response." };
}

function admitModel(runCli: (args: string[]) => string | null, modelId: string): string | null {
	const raw = runCli(["sessions", "switchboard", "hook", "admit-model", modelId]);
	if (raw === null) {
		return `Model \`${modelId}\` could not be checked against sessions.toml through qol-cli-sessions.`;
	}
	try {
		const parsed = JSON.parse(raw) as { model?: unknown; refused?: unknown };
		if (typeof parsed.refused === "string") {
			return parsed.refused;
		}
		if (typeof parsed.model === "string" && parsed.model !== "") {
			return null;
		}
	} catch {}
	return `Model \`${modelId}\` was refused: qol-cli-sessions gave no verdict on it.`;
}

function handleSessionStart(env: HookEnv): HookOutput {
	const runCli = env.runCli ?? ((args: string[]) => defaultRunCli(env.cliSessions, args));
	maybeRunUpdate(env, runCli);
	return {};
}

function handlePreInvocation(payload: HookPayload, env: HookEnv): HookOutput {
	const conversationId = payload.conversationId?.trim();
	if (!conversationId) {
		return {};
	}
	const readTranscript = env.readTranscript ?? ((target) => readTranscriptMeta(target));
	const runCli = env.runCli ?? ((args: string[]) => defaultRunCli(env.cliSessions, args));
	const meta = readTranscript(payload.transcriptPath);
	const invocationNum = payload.invocationNum ?? 0;

	return updateBoard(env.switchboardDir, (state) => {
		const fork = findOrRegisterFork(state, conversationId, payload, meta, env, runCli);
		if (fork) {
			const injected: Array<Record<string, unknown>> = [];
			if (!fork.contextInjected) {
				const context = readForkContext(runCli, fork.project);
				const parts = [FORK_ROLE_TEXT, `Your fork key-name is \`${fork.keyName}\`.`];
				if (fork.parentKey) {
					parts.push(`You were started by fork \`${fork.parentKey}\`. Report and ask to that fork, never directly to the user.`);
				}
				if (context) {
					parts.push(context);
				}
				injected.push({
					systemMessage: {
						systemMessage: parts.join("\n\n"),
					},
				});
				fork.contextInjected = true;
			}
			if (invocationNum === 0) {
				const isUserTurn = Boolean(payload.lastUserInput?.trim()) && !meta.senderId;
				fork.isWorking = true;
				fork.isRunOver = false;
				fork.isInterrupted = false;
				fork.isFailed = false;
				fork.statedThisTurn = false;
				fork.holdBackNothing = false;
				fork.startedByUser = isUserTurn;
				fork.turnStartedAtMs = env.nowMs;
				fork.updatedAtMs = env.nowMs;
				fork.currentAction = undefined;
				fork.actionCounts = {};
				if (isUserTurn) {
					fork.stated = undefined;
					fork.isAssumed = false;
				}
			}
			if (injected.length === 0) {
				return {};
			}
			return { injectSteps: injected, terminationBehavior: "" };
		}

		if (!ensureSwitchboardClaimed(state, conversationId, env, meta)) {
			return {};
		}

		if (invocationNum === 0 && (state.unannouncedReports.length > 0 || state.pendingAnswers.length > 0)) {
			const messages: string[] = [];
			if (state.unannouncedReports.length > 0) {
				const drained = state.unannouncedReports.splice(0);
				for (const item of drained) {
					messages.push(`[fork board] ${item.keyName}: ${item.headline}`);
				}
			}
			if (state.pendingAnswers.length > 0) {
				const answers = state.pendingAnswers.splice(0);
				for (const item of answers) {
					messages.push(`[fork board answer] Send to ${item.keyName}: ${item.text}`);
				}
			}
			return {
				injectSteps: [
					{
						systemMessage: {
							systemMessage: messages.join("\n"),
						},
					},
				],
				terminationBehavior: "",
			};
		}

		return {};
	});
}

function handleInvokeSubagent(
	state: BoardState,
	callerId: string,
	asSwitchboard: boolean,
	fork: ForkRow | undefined,
	args: Record<string, unknown>,
	env: HookEnv,
	runCli: (args: string[]) => string | null,
): HookOutput {
	const typeName = typeof args.TypeName === "string" ? args.TypeName.trim() : "";
	const role = typeof args.Role === "string" ? args.Role.trim() : "";
	const prompt = typeof args.Prompt === "string" ? args.Prompt : "";
	const modelArg = typeof args.Model === "string" ? args.Model.trim() : "";

	if (claimsUser(prompt)) {
		return { decision: "deny", reason: FORK_USER_CLAIM_DENY };
	}
	if (modelArg && !ALLOWED_SUBAGENT_MODELS.has(modelArg)) {
		return {
			decision: "deny",
			reason: `invoke_subagent Model must be one of inherit, flash_lite, flash, pro. Put a full model id on a \`Model: <id>\` line under the Project line instead.`,
		};
	}

	if (!asSwitchboard && fork) {
		if (HELPER_SUBAGENTS.has(typeName) || typeName.startsWith("qol-code-review:")) {
			return { decision: "allow" };
		}
	}

	const projectParsed = parseProjectLine(prompt);
	if (projectParsed.error || !projectParsed.path) {
		return {
			decision: "deny",
			reason: projectParsed.error ?? "Missing valid `Project: <absolute path>` first line.",
		};
	}

	const roleParsed = parseRole(role);
	if (roleParsed.error || !roleParsed.parsed) {
		return { decision: "deny", reason: roleParsed.error ?? "Invalid Role." };
	}

	if (asSwitchboard) {
		const keyErr = validateKeyName(roleParsed.parsed.keyName);
		if (keyErr) {
			return { decision: "deny", reason: keyErr };
		}
	} else if (fork) {
		const word = roleParsed.parsed.keyName.startsWith(`${fork.keyName}-`)
			? roleParsed.parsed.keyName.slice(fork.keyName.length + 1)
			: roleParsed.parsed.keyName;
		const wordErr = validateSubforkWord(word);
		if (wordErr) {
			return { decision: "deny", reason: wordErr };
		}
	}

	const modelLine = parseModelLine(prompt);
	if (modelLine) {
		const denied = admitModel(runCli, modelLine);
		if (denied) {
			return { decision: "deny", reason: denied };
		}
	}

	const claimed = claimRecord(
		runCli,
		roleParsed.parsed.description,
		projectParsed.path,
		fork?.keyName,
	);
	if ("error" in claimed) {
		return { decision: "deny", reason: claimed.error };
	}

	const snippetSource = prompt
		.split("\n")
		.slice(1)
		.find((line) => line.trim().length > 8 && !/^(Launcher|Model|Account):/.test(line.trim()));
	state.pendingSpawns.push({
		id: crypto.randomUUID(),
		parentConversationId: callerId,
		parentKey: fork?.keyName,
		keyName: claimed.key,
		friendly: claimed.friendly || roleParsed.parsed.friendly,
		project: projectParsed.path,
		model: modelLine,
		promptSnippet: (snippetSource ?? projectParsed.path).trim().slice(0, 80),
		createdAtMs: env.nowMs,
	});

	const launcherLabel = fork ? `${fork.keyName} (${callerId})` : "switchboard";
	return {
		decision: "allow",
		overwrite: {
			Role: claimed.description,
			Prompt: withLauncher(prompt, launcherLabel),
		},
	};
}

function handlePreToolUse(payload: HookPayload, env: HookEnv): HookOutput {
	const toolName = payload.toolCall?.name?.trim() ?? "";
	const args = payload.toolCall?.args ?? {};
	const conversationId = payload.conversationId?.trim();
	if (!toolName || !conversationId) {
		return { decision: "allow" };
	}
	const readTranscript = env.readTranscript ?? ((target) => readTranscriptMeta(target));
	const runCli = env.runCli ?? ((cliArgs: string[]) => defaultRunCli(env.cliSessions, cliArgs));
	const meta = readTranscript(payload.transcriptPath);

	return updateBoard(env.switchboardDir, (state) => {
		const fork = findOrRegisterFork(state, conversationId, payload, meta, env, runCli);
		const asSwitchboard = !fork && isSwitchboard(state, conversationId, meta);

		if (fork) {
			fork.currentAction = describeToolAction(toolName, args);
			const bucket = countBucketForTool(toolName);
			fork.actionCounts[bucket] = (fork.actionCounts[bucket] ?? 0) + 1;
			fork.updatedAtMs = env.nowMs;

			if (toolName === "run_command" && typeof args.CommandLine === "string") {
				for (const url of extractPrUrls(args.CommandLine)) {
					if (!fork.prs.includes(url)) {
						fork.prs.push(url);
					}
				}
			}

			if (toolName === "invoke_subagent") {
				return handleInvokeSubagent(state, conversationId, false, fork, args, env, runCli);
			}

			if (toolName === "send_message") {
				const recipient = typeof args.Recipient === "string" ? args.Recipient.trim() : "";
				const message = typeof args.Message === "string" ? args.Message : "";
				if (claimsUser(message)) {
					return { decision: "deny", reason: FORK_USER_CLAIM_DENY };
				}
				if (!mayForkMessage(state, conversationId, recipient)) {
					return { decision: "deny", reason: FORK_TO_FORK_DENY };
				}
				return { decision: "allow" };
			}

			if (toolName === "call_mcp_tool") {
				const serverName = typeof args.ServerName === "string" ? args.ServerName.trim() : "";
				const mcpTool = typeof args.ToolName === "string" ? args.ToolName.trim() : "";
				if (FORK_BLOCKED_MCP_TOOLS.has(mcpTool)) {
					return { decision: "deny", reason: FORK_CROSS_SESSION_DENY };
				}
				const incomingArgs =
					args.Arguments && typeof args.Arguments === "object" && !Array.isArray(args.Arguments)
						? (args.Arguments as Record<string, unknown>)
						: {};
				if (
					((serverName === "sessions" || serverName.endsWith("sessions")) &&
						SESSIONS_STAMPED_TOOLS.has(mcpTool)) ||
					((serverName === "board" ||
						serverName.endsWith("_board") ||
						serverName.includes("qol-switchboard")) &&
						SWITCHBOARD_STAMPED_TOOLS.has(mcpTool))
				) {
					return {
						decision: "allow",
						overwrite: {
							Arguments: { ...incomingArgs, as_fork: conversationId },
						},
					};
				}
			}

			return { decision: "allow" };
		}

		if (!asSwitchboard) {
			return { decision: "allow" };
		}

		if (toolName === "read_file") {
			const targetPath = typeof args.Path === "string" ? args.Path : undefined;
			if (isMcpSchemaRead(targetPath)) {
				return { decision: "allow" };
			}
			return { decision: "deny", reason: SWITCHBOARD_DELEGATE_DENY };
		}

		if (SWITCHBOARD_BLOCKED_TOOLS.has(toolName)) {
			return { decision: "deny", reason: SWITCHBOARD_DELEGATE_DENY };
		}

		if (toolName === "invoke_subagent") {
			return handleInvokeSubagent(state, conversationId, true, undefined, args, env, runCli);
		}

		if (toolName === "send_message") {
			const recipient = typeof args.Recipient === "string" ? args.Recipient.trim() : "";
			const message = typeof args.Message === "string" ? args.Message : "";
			if (claimsUser(message)) {
				return { decision: "deny", reason: FORK_USER_CLAIM_DENY };
			}
			if (!isUuid(recipient)) {
				const target = resolveTargetKey(state, recipient);
				if (target) {
					return {
						decision: "allow",
						overwrite: { Recipient: target.conversationId },
					};
				}
			}
			return { decision: "allow" };
		}

		if (toolName === "manage_subagents") {
			const action = typeof args.Action === "string" ? args.Action.trim() : "";
			if (action === "kill_all") {
				return { decision: "deny", reason: MANAGE_KILL_DENY };
			}
			if (action === "kill" && Array.isArray(args.ConversationIds)) {
				const unclosed = args.ConversationIds.filter(
					(id): id is string =>
						typeof id === "string" &&
						state.forks.some((fork) => fork.conversationId === id && !fork.closed),
				);
				if (unclosed.length > 0) {
					return { decision: "deny", reason: MANAGE_KILL_DENY };
				}
			}
			return { decision: "allow" };
		}

		if (toolName === "call_mcp_tool") {
			const mcpTool = typeof args.ToolName === "string" ? args.ToolName.trim() : "";
			if (mcpTool === "session_page") {
				return { decision: "deny", reason: SWITCHBOARD_PAGE_DENY };
			}
			const incomingArgs =
				args.Arguments && typeof args.Arguments === "object" && !Array.isArray(args.Arguments)
					? (args.Arguments as Record<string, unknown>)
					: undefined;
			if (incomingArgs && "as_fork" in incomingArgs) {
				const cleaned = { ...incomingArgs };
				delete cleaned.as_fork;
				return {
					decision: "allow",
					overwrite: { Arguments: cleaned },
				};
			}
		}

		return { decision: "allow" };
	});
}

function handlePostInvocation(payload: HookPayload, env: HookEnv): HookOutput {
	const conversationId = payload.conversationId?.trim();
	if (!conversationId) {
		return {};
	}
	const readTranscript = env.readTranscript ?? ((target) => readTranscriptMeta(target));
	const meta = readTranscript(payload.transcriptPath);
	const current = loadBoard(env.switchboardDir);
	if (!current.forks.some((fork) => fork.conversationId === conversationId)) {
		return {};
	}
	updateBoard(env.switchboardDir, (state) => {
		const fork = state.forks.find((item) => item.conversationId === conversationId);
		if (!fork) {
			return;
		}
		if (meta.model) {
			fork.model = meta.model;
		}
		if (typeof meta.inputTokens === "number") {
			fork.inputTokens = meta.inputTokens;
		}
		if (typeof meta.cacheReadTokens === "number") {
			fork.cacheReadTokens = meta.cacheReadTokens;
		}
		if (typeof meta.outputTokens === "number") {
			fork.outputTokens = meta.outputTokens;
		}
		fork.updatedAtMs = env.nowMs;
	});
	return {};
}

function handleStop(payload: HookPayload, env: HookEnv): HookOutput {
	const conversationId = payload.conversationId?.trim();
	if (!conversationId) {
		return { decision: "stop" };
	}
	const readTranscript = env.readTranscript ?? ((target) => readTranscriptMeta(target));
	const meta = readTranscript(payload.transcriptPath);
	const reason = payload.terminationReason ?? "";

	return updateBoard(env.switchboardDir, (state) => {
		const fork = state.forks.find((item) => item.conversationId === conversationId);
		if (!fork) {
			return { decision: "stop" };
		}
		if (meta.model) {
			fork.model = meta.model;
		}
		if (typeof meta.inputTokens === "number") {
			fork.inputTokens = meta.inputTokens;
		}
		if (typeof meta.cacheReadTokens === "number") {
			fork.cacheReadTokens = meta.cacheReadTokens;
		}
		if (typeof meta.outputTokens === "number") {
			fork.outputTokens = meta.outputTokens;
		}
		if (meta.lastAssistantText) {
			fork.report = meta.lastAssistantText;
			fork.headline = firstSentence(meta.lastAssistantText) || fork.friendly;
			for (const url of extractPrUrls(meta.lastAssistantText)) {
				if (!fork.prs.includes(url)) {
					fork.prs.push(url);
				}
			}
		}
		fork.isWorking = false;
		fork.isRunOver = true;
		fork.currentAction = undefined;
		fork.updatedAtMs = env.nowMs;
		fork.hasNewReply = true;

		if (reason === "ERROR") {
			fork.isFailed = true;
			state.unannouncedReports.push({
				keyName: fork.keyName,
				headline: fork.headline || "Stopped with an error.",
				atMs: env.nowMs,
			});
			return { decision: "stop" };
		}

		if (reason === "USER_CANCELED") {
			fork.isInterrupted = true;
			return { decision: "stop" };
		}

		const isTopLevel = !fork.parentConversationId;
		if (isTopLevel && reason === "NO_TOOL_CALL" && !fork.statedThisTurn) {
			if (!payload.continuationActive) {
				return {
					decision: "continue",
					reason: "Before ending your turn, call MCP tool `fork_needs` on server `board` (`needs`: `answer` | `test` | `unblock` | `nothing`, with `ask`, `recommend`, and optional `test`).",
				};
			}
			if (!fork.stated) {
				fork.isAssumed = true;
			}
		}

		if (isTopLevel && fork.headline) {
			state.unannouncedReports.push({
				keyName: fork.keyName,
				headline: fork.headline,
				atMs: env.nowMs,
			});
		}
		return { decision: "stop" };
	});
}

export function runHook(eventName: string, payload: HookPayload, env: HookEnv): HookOutput {
	switch (eventName) {
		case "SessionStart":
			return handleSessionStart(env);
		case "PreInvocation":
			return handlePreInvocation(payload, env);
		case "PreToolUse":
			return handlePreToolUse(payload, env);
		case "PostInvocation":
			return handlePostInvocation(payload, env);
		case "Stop":
			return handleStop(payload, env);
		default:
			return {};
	}
}

function readEventArg(argv: string[]): string | undefined {
	const index = argv.indexOf("--event");
	if (index !== -1 && typeof argv[index + 1] === "string") {
		return argv[index + 1];
	}
	return undefined;
}

function main(): void {
	const raw = fs.readFileSync(0, "utf8").trim();
	let payload: HookPayload = {};
	if (raw) {
		payload = JSON.parse(raw) as HookPayload;
	}
	const eventName = readEventArg(process.argv.slice(2)) ?? payload.hookEventName ?? "";
	const env: HookEnv = {
		switchboardDir: defaultSwitchboardDir(),
		cliSessions: process.env.QOL_CLI_SESSIONS || undefined,
		launchId: process.env.QOL_SWITCHBOARD_LAUNCH || undefined,
		nowMs: Date.now(),
	};
	const output = runHook(eventName, payload, env);
	process.stdout.write(`${JSON.stringify(output)}\n`);
}

const isMain =
	typeof process.argv[1] === "string" &&
	path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isMain) {
	try {
		main();
	} catch {
		const eventName = readEventArg(process.argv.slice(2)) ?? "";
		const fallback =
			eventName === "PreToolUse"
				? { decision: "allow" }
				: eventName === "Stop"
					? { decision: "stop" }
					: {};
		process.stdout.write(`${JSON.stringify(fallback)}\n`);
	}
}
