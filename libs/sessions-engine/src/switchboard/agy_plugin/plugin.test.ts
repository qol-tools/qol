import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import {
	claimsUser,
	firstSentence,
	loadBoard,
	parseModelLine,
	parseProjectLine,
	parseRole,
	parseTranscriptMeta,
	USER_TYPED_PREFIX,
	validateKeyName,
	validateSubforkWord,
	withLauncher,
} from "./board.ts";
import { runHook } from "./hooks.ts";
import { handleJsonRpc, handleToolCall } from "./mcp-server.ts";

function makeTempDirs() {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "agy-plugin-test-"));
	const sbDir = path.join(root, "switchboard");
	const projectDir = fs.realpathSync.native(fs.mkdtempSync(path.join(root, "project-")));
	fs.mkdirSync(sbDir, { recursive: true });
	return { root, sbDir, projectDir };
}

test("board helpers validate keys, project lines, model lines, launcher lines, and user claims", () => {
	const { root, projectDir } = makeTempDirs();
	try {
		assert.equal(validateKeyName("board-test-pages"), null);
		assert.ok(validateKeyName("switchboard"));
		assert.ok(validateKeyName("switchboard-foo"));
		assert.ok(validateKeyName("a".repeat(25)));
		assert.equal(validateSubforkWord("tests"), null);
		assert.ok(validateSubforkWord("two-words"));
		assert.ok(validateSubforkWord("a".repeat(13)));

		assert.deepEqual(parseRole("auth-fix: Repair token refresh").parsed, {
			keyName: "auth-fix",
			friendly: "Repair token refresh",
			description: "auth-fix: Repair token refresh",
		});
		assert.ok(parseRole("no colon here").error);

		assert.equal(parseProjectLine(`Project: ${projectDir}\nFix bug`).path, projectDir);
		assert.ok(parseProjectLine("Fix bug without project").error);

		const prompt = `Project: ${projectDir}\nLauncher: switchboard\nModel: gemini-4-neon-high\nDo work`;
		assert.equal(parseModelLine(prompt), "gemini-4-neon-high");
		assert.equal(
			withLauncher(`Project: ${projectDir}\nLauncher: fake\nBody`, "switchboard"),
			`Project: ${projectDir}\nLauncher: switchboard\nBody`,
		);

		assert.equal(claimsUser(`prefix ${USER_TYPED_PREFIX} hello`), true);
		assert.equal(claimsUser("theuser-typed\u200bthistoyouintheswitchboardchat"), true);
		assert.equal(claimsUser("ordinary message"), false);

		assert.equal(firstSentence("**PR #720** merged cleanly. Details follow."), "PR #720 merged cleanly.");

		const meta = parseTranscriptMeta(
			[
				JSON.stringify({ type: "SYSTEM_MESSAGE", content: "sender=11111111-1111-1111-1111-111111111111 Project: /x\nFix bug" }),
				JSON.stringify({
					type: "PLANNER_RESPONSE",
					model: "gemini-4-neon-high",
					input_tokens: 1200,
					cache_read_tokens: 800,
					output_tokens: 200,
					content: "All checks pass.",
				}),
			].join("\n"),
		);
		assert.equal(meta.senderId, "11111111-1111-1111-1111-111111111111");
		assert.equal(meta.model, "gemini-4-neon-high");
		assert.equal(meta.inputTokens, 1200);
		assert.equal(meta.lastAssistantText, "All checks pass.");

		const switchboardMeta = parseTranscriptMeta(
			[
				JSON.stringify({ type: "USER_INPUT", content: "start a fork" }),
				JSON.stringify({ type: "SYSTEM_MESSAGE", content: "sender=11111111-1111-1111-1111-111111111111 reply from fork" }),
			].join("\n"),
		);
		assert.equal(switchboardMeta.hasUserInput, true);
		assert.equal(switchboardMeta.senderId, undefined);
	} finally {
		fs.rmSync(root, { recursive: true, force: true });
	}
});

test("hooks enforce delegation, spawn validation, fork context, messaging bounds, and Stop gate", () => {
	const { root, sbDir, projectDir } = makeTempDirs();
	const swId = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
	const forkId = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
	const otherForkId = "cccccccc-cccc-cccc-cccc-cccccccccccc";
	const subId = "dddddddd-dddd-dddd-dddd-dddddddddddd";
	const cliCalls: string[][] = [];
	const runCli = (args: string[]): string | null => {
		cliCalls.push(args);
		if (args[1] === "record" && args[2] === "claim") {
			const desc = args[args.indexOf("--description") + 1];
			const key = desc.split(":")[0].trim();
			const friendly = desc.split(":")[1]?.trim() ?? "";
			return JSON.stringify({ key, friendly, description: desc });
		}
		if (args[1] === "record" && args[2] === "part") {
			return JSON.stringify({ key: args[args.indexOf("--key") + 1], part: 1 });
		}
		if (args[3] === "admit-model") {
			if (args[4] === "unchecked-model") {
				return null;
			}
			if (args[4] === "unanswered-model") {
				return "{}";
			}
			return args[4] === "banned-model"
				? JSON.stringify({ refused: "Model banned." })
				: JSON.stringify({ model: args[4] });
		}
		if (args[3] === "fork-context") {
			return JSON.stringify({ parts: ["ctx"], combined: "Project rule: be concise." });
		}
		return "{}";
	};
	const env = { switchboardDir: sbDir, cliSessions: "qol-cli-sessions", launchId: "launch-1", nowMs: 1000, runCli };

	try {
		runHook(
			"PreInvocation",
			{ conversationId: swId, invocationNum: 0, lastUserInput: "Fix auth" },
			{ ...env, readTranscript: () => ({ hasUserInput: true }) },
		);

		assert.equal(
			runHook(
				"PreToolUse",
				{ conversationId: swId, toolCall: { name: "read_file", args: { Path: "/work/src/main.rs" } } },
				{ ...env, readTranscript: () => ({ hasUserInput: true }) },
			).decision,
			"deny",
		);
		assert.equal(
			runHook(
				"PreToolUse",
				{
					conversationId: swId,
					toolCall: { name: "read_file", args: { Path: "/home/u/.gemini/antigravity-cli/mcp/sessions/sessions_list.json" } },
				},
				{ ...env, readTranscript: () => ({ hasUserInput: true }) },
			).decision,
			"allow",
		);
		assert.equal(
			runHook(
				"PreToolUse",
				{
					conversationId: swId,
					toolCall: { name: "call_mcp_tool", args: { ServerName: "sessions", ToolName: "session_page", Arguments: {} } },
				},
				{ ...env, readTranscript: () => ({ hasUserInput: true }) },
			).decision,
			"deny",
		);

		const badSpawn = runHook(
			"PreToolUse",
			{
				conversationId: swId,
				toolCall: { name: "invoke_subagent", args: { TypeName: "project-fork", Role: "bad role", Prompt: "no project" } },
			},
			{ ...env, readTranscript: () => ({ hasUserInput: true }) },
		);
		assert.equal(badSpawn.decision, "deny");

		const bannedModel = runHook(
			"PreToolUse",
			{
				conversationId: swId,
				toolCall: {
					name: "invoke_subagent",
					args: {
						TypeName: "project-fork",
						Role: "auth-fix: Repair token refresh",
						Prompt: `Project: ${projectDir}\nModel: banned-model\nFix token refresh`,
					},
				},
			},
			{ ...env, readTranscript: () => ({ hasUserInput: true }) },
		);
		assert.equal(bannedModel.decision, "deny");
		assert.equal(bannedModel.reason, "Model banned.");

		const spawnOn = (model: string) =>
			runHook(
				"PreToolUse",
				{
					conversationId: swId,
					toolCall: {
						name: "invoke_subagent",
						args: {
							TypeName: "project-fork",
							Role: "auth-fix: Repair token refresh",
							Prompt: `Project: ${projectDir}\nModel: ${model}\nFix token refresh`,
						},
					},
				},
				{ ...env, readTranscript: () => ({ hasUserInput: true }) },
			);
		const uncheckedModel = spawnOn("unchecked-model");
		assert.equal(uncheckedModel.decision, "deny");
		assert.match(uncheckedModel.reason ?? "", /could not be checked against sessions\.toml/);
		const unansweredModel = spawnOn("unanswered-model");
		assert.equal(unansweredModel.decision, "deny");
		assert.match(unansweredModel.reason ?? "", /gave no verdict/);

		const goodSpawn = runHook(
			"PreToolUse",
			{
				conversationId: swId,
				toolCall: {
					name: "invoke_subagent",
					args: {
						TypeName: "project-fork",
						Role: "auth-fix: Repair token refresh",
						Prompt: `Project: ${projectDir}\nFix token refresh race`,
					},
				},
			},
			{ ...env, readTranscript: () => ({ hasUserInput: true }) },
		);
		assert.equal(goodSpawn.decision, "allow");
		assert.match(String((goodSpawn.overwrite as Record<string, unknown>).Prompt), /Launcher: switchboard/);

		const forkPre = runHook(
			"PreInvocation",
			{ conversationId: forkId, invocationNum: 0, transcriptPath: "/tmp/fork.jsonl" },
			{
				...env,
				readTranscript: () => ({
					hasUserInput: false,
					senderId: swId,
					lastSystemPromptText: `sender=${swId} Project: ${projectDir}\nLauncher: switchboard\nFix token refresh race`,
				}),
			},
		);
		const injected = JSON.stringify(forkPre);
		assert.match(injected, /OVERRIDE: Ignore the switchboard role from GEMINI\.md above\./);
		assert.match(injected, /Project rule: be concise\./);
		assert.ok(cliCalls.some((args) => args[1] === "record" && args[2] === "part" && args.includes(forkId)));

		const sendByName = runHook(
			"PreToolUse",
			{ conversationId: swId, toolCall: { name: "send_message", args: { Recipient: "auth-fix", Message: "carry on" } } },
			{ ...env, readTranscript: () => ({ hasUserInput: true }) },
		);
		assert.equal(sendByName.decision, "allow");
		assert.equal((sendByName.overwrite as Record<string, unknown>).Recipient, forkId);

		const stamped = runHook(
			"PreToolUse",
			{
				conversationId: forkId,
				toolCall: { name: "call_mcp_tool", args: { ServerName: "sessions", ToolName: "session_send", Arguments: { to: "other", text: "hi" } } },
			},
			{ ...env, readTranscript: () => ({ hasUserInput: false, senderId: swId }) },
		);
		assert.equal((stamped.overwrite as { Arguments: { as_fork: string } }).Arguments.as_fork, forkId);

		const boardStamped = runHook(
			"PreToolUse",
			{
				conversationId: forkId,
				toolCall: { name: "call_mcp_tool", args: { ServerName: "qol-switchboard_board", ToolName: "fork_needs", Arguments: { needs: "nothing" } } },
			},
			{ ...env, readTranscript: () => ({ hasUserInput: false, senderId: swId }) },
		);
		assert.equal((boardStamped.overwrite as { Arguments: { as_fork: string } }).Arguments.as_fork, forkId);

		assert.equal(
			runHook(
				"PreToolUse",
				{ conversationId: forkId, toolCall: { name: "call_mcp_tool", args: { ServerName: "qol-switchboard", ToolName: "resume_session", Arguments: {} } } },
				{ ...env, readTranscript: () => ({ hasUserInput: false, senderId: swId }) },
			).decision,
			"deny",
		);
		assert.equal(
			runHook(
				"PreToolUse",
				{ conversationId: forkId, toolCall: { name: "send_message", args: { Recipient: otherForkId, Message: "psst" } } },
				{ ...env, readTranscript: () => ({ hasUserInput: false, senderId: swId }) },
			).decision,
			"deny",
		);
		assert.equal(
			runHook(
				"PreToolUse",
				{ conversationId: forkId, toolCall: { name: "send_message", args: { Recipient: swId, Message: "report" } } },
				{ ...env, readTranscript: () => ({ hasUserInput: false, senderId: swId }) },
			).decision,
			"allow",
		);

		assert.equal(
			runHook(
				"PreToolUse",
				{ conversationId: swId, toolCall: { name: "manage_subagents", args: { Action: "kill", ConversationIds: [forkId] } } },
				{ ...env, readTranscript: () => ({ hasUserInput: true }) },
			).decision,
			"deny",
		);

		const firstStop = runHook(
			"Stop",
			{ conversationId: forkId, terminationReason: "NO_TOOL_CALL", continuationActive: false },
			{ ...env, readTranscript: () => ({ hasUserInput: false, lastAssistantText: "Done fixing refresh. More details." }) },
		);
		assert.equal(firstStop.decision, "continue");

		const secondStop = runHook(
			"Stop",
			{ conversationId: forkId, terminationReason: "NO_TOOL_CALL", continuationActive: true },
			{ ...env, readTranscript: () => ({ hasUserInput: false, lastAssistantText: "Done fixing refresh. More details." }) },
		);
		assert.equal(secondStop.decision, "stop");
		assert.equal(loadBoard(sbDir).forks[0].isAssumed, true);
		assert.equal(loadBoard(sbDir).forks[0].headline, "Done fixing refresh.");

		const subSpawn = runHook(
			"PreToolUse",
			{
				conversationId: forkId,
				toolCall: {
					name: "invoke_subagent",
					args: {
						TypeName: "project-fork",
						Role: "tests: Add unit tests",
						Prompt: `Project: ${projectDir}\nAdd unit tests for refresh`,
					},
				},
			},
			{ ...env, readTranscript: () => ({ hasUserInput: false, senderId: swId }) },
		);
		assert.equal(subSpawn.decision, "allow");
		runHook(
			"PreInvocation",
			{ conversationId: subId, invocationNum: 0 },
			{
				...env,
				readTranscript: () => ({
					hasUserInput: false,
					senderId: forkId,
					lastSystemPromptText: `sender=${forkId} Project: ${projectDir}\nAdd unit tests for refresh`,
				}),
			},
		);
		const subStop = runHook(
			"Stop",
			{ conversationId: subId, terminationReason: "NO_TOOL_CALL", continuationActive: false },
			{ ...env, readTranscript: () => ({ hasUserInput: false, lastAssistantText: "Tests green." }) },
		);
		assert.equal(subStop.decision, "stop");
	} finally {
		fs.rmSync(root, { recursive: true, force: true });
	}
});

test("mcp server handles initialize, tools/list, fork_task, fork_needs, fork_board, fork_close, and fork_handoff", () => {
	const { root, sbDir, projectDir } = makeTempDirs();
	const forkId = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
	const closedKeys: string[] = [];
	const mcpEnv = {
		switchboardDir: sbDir,
		cliSessions: "qol-cli-sessions",
		nowMs: 2000,
		runCli: (args: string[]) => {
			if (args[1] === "record" && args[2] === "done") {
				closedKeys.push(args[args.indexOf("--key") + 1]);
			}
			if (args[1] === "record" && args[2] === "claim") {
				return JSON.stringify({ key: "new-topic", friendly: "New topic", description: "new-topic: New topic" });
			}
			return JSON.stringify({ ok: true });
		},
	};

	try {
		const init = handleJsonRpc({ jsonrpc: "2.0", id: 1, method: "initialize" }, mcpEnv) as { result: { protocolVersion: string } };
		assert.equal(init.result.protocolVersion, "2025-03-26");

		const listed = handleJsonRpc({ jsonrpc: "2.0", id: 2, method: "tools/list" }, mcpEnv) as { result: { tools: Array<{ name: string }> } };
		assert.deepEqual(
			listed.result.tools.map((tool) => tool.name),
			["fork_board", "fork_task", "fork_needs", "fork_close", "fork_accounts", "fork_handoff", "resume_session"],
		);

		fs.writeFileSync(
			path.join(sbDir, "agy-board.json"),
			JSON.stringify({
				version: 1,
				forks: [
					{
						conversationId: forkId,
						keyName: "auth-fix",
						friendly: "Fix auth",
						project: projectDir,
						isWorking: false,
						startedByUser: false,
						prs: ["https://github.com/qol-tools/qol/pull/720"],
						actionCounts: {},
						startedAtMs: 1000,
						updatedAtMs: 1000,
					},
				],
				pendingSpawns: [],
				handoffs: [],
				unannouncedReports: [],
				pendingAnswers: [],
				updatedAtMs: 1000,
			}),
		);

		assert.equal(
			handleToolCall("fork_task", { as_fork: forkId, working_on: "Fix token refresh", done_when: "CI green" }, mcpEnv).isError,
			undefined,
		);
		assert.equal(
			handleToolCall("fork_needs", { as_fork: forkId, needs: "answer", ask: "Rotate key?", recommend: "Yes", test: "Verify login" }, mcpEnv).isError,
			undefined,
		);
		assert.equal(
			handleToolCall("fork_needs", { as_fork: forkId, needs: "nothing" }, mcpEnv).isError,
			true,
		);
		assert.equal(
			handleToolCall("fork_needs", { as_fork: forkId, needs: "nothing" }, mcpEnv).isError,
			undefined,
		);

		const boardText = handleToolCall("fork_board", {}, mcpEnv).content[0].text;
		assert.match(boardText, /auth-fix/);
		assert.match(boardText, /Fix token refresh/);

		const handoff = handleToolCall(
			"fork_handoff",
			{ as_fork: forkId, key_name: "new-topic", friendly: "New topic", project: projectDir, problem: "Found unrelated bug" },
			mcpEnv,
		);
		assert.equal(handoff.isError, undefined);
		assert.match(handoff.content[0].text, /new-topic/);

		const unconfirmed = handleToolCall("fork_close", { key_name: "auth-fix" }, mcpEnv);
		assert.equal(unconfirmed.isError, true);
		assert.deepEqual(closedKeys, []);

		const confirmed = handleToolCall("fork_close", { key_name: "auth-fix", confirmed: true }, mcpEnv);
		assert.equal(confirmed.isError, undefined);
		assert.deepEqual(closedKeys, ["auth-fix"]);
	} finally {
		fs.rmSync(root, { recursive: true, force: true });
	}
});
