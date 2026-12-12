import * as fs from "node:fs";
import * as path from "node:path";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { StringEnum } from "@earendil-works/pi-ai";
import { Type } from "typebox";

const FORK_ID = process.env.QOL_FORK_ID ?? "";
const FORK_KEY = process.env.QOL_FORK_KEY ?? FORK_ID;
const FORK_PARENT = process.env.QOL_FORK_PARENT ?? "";
const CLI_SESSIONS = process.env.QOL_CLI_SESSIONS ?? "qol-cli-sessions";
const SWITCHBOARD_DIR = process.env.QOL_SWITCHBOARD_DIR ?? "";
const FORK_STATE_DIR = path.join(SWITCHBOARD_DIR || ".", "pi-fork-states");
const HANDOFFS_DIR = path.join(SWITCHBOARD_DIR || ".", "pi-handoffs");

let declaredNeedsThisTurn = false;

const FORBIDDEN_FORK_TOOLS = new Set([
	"mcp__sessions__session_fork",
	"mcp__sessions__session_spawn",
	"mcp__sessions__session_reopen",
	"mcp__sessions__session_close",
	"resume_session",
	"fork_start",
	"fork_send",
	"fork_stop",
]);

function writeForkSignal(file: string, payload: unknown): void {
	if (!SWITCHBOARD_DIR || !FORK_ID) {
		return;
	}
	fs.mkdirSync(FORK_STATE_DIR, { recursive: true });
	const tmp = `${file}.tmp.${process.pid}`;
	fs.writeFileSync(tmp, JSON.stringify(payload), "utf8");
	fs.renameSync(tmp, file);
}

export default function forkWorkerExtension(pi: ExtensionAPI): void {
	if (CLI_SESSIONS) {
		const env: Record<string, string> = {};
		if (process.env.PATH) {
			env.PATH = process.env.PATH;
		}
		if (process.env.QOL_SWITCHBOARD_PAGES) {
			env.QOL_SWITCHBOARD_PAGES = process.env.QOL_SWITCHBOARD_PAGES;
		}
		pi.registerMcpServer("sessions", {
			command: CLI_SESSIONS,
			args: ["mcp", "--profile", "switchboard"],
			...(Object.keys(env).length > 0 ? { env } : {}),
		});
	}

	pi.registerTool({
		name: "fork_task",
		label: "Fork Task",
		description:
			"Record what this fork is currently working on and its definition of done for the switchboard board. Call this before starting work and whenever the goal changes.",
		parameters: Type.Object({
			working_on: Type.String({
				description: "One plain sentence naming the bug, feature or PR being worked on.",
			}),
			done_when: Type.String({
				description: "What must be true for the user to consider this finished.",
			}),
		}),
		async execute(_toolCallId, params) {
			writeForkSignal(path.join(FORK_STATE_DIR, `${FORK_ID}.task.json`), {
				forkId: FORK_ID,
				working_on: params.working_on,
				done_when: params.done_when,
				atMs: Date.now(),
			});
			return {
				content: [{ type: "text", text: "Updated fork task on the board." }],
				details: params,
			};
		},
	});

	pi.registerTool({
		name: "fork_needs",
		label: "Fork Needs",
		description:
			"Declare whether this fork needs the user at the end of this turn. Call this as your final tool call before ending every turn.",
		parameters: Type.Object({
			needs: StringEnum(["answer", "test", "unblock", "nothing"] as const, {
				description:
					"answer = question/decision for user; test = user can try by hand; unblock = user action needed; nothing = reporting or waiting.",
			}),
			ask: Type.Optional(
				Type.String({ description: "One sentence saying what the user must answer, try, or unblock." }),
			),
			recommend: Type.Optional(
				Type.String({ description: "Recommended reply for `answer`." }),
			),
			test: Type.Optional(
				Type.String({ description: "Manual test description when a hand test still waits." }),
			),
		}),
		async execute(_toolCallId, params) {
			declaredNeedsThisTurn = true;
			writeForkSignal(path.join(FORK_STATE_DIR, `${FORK_ID}.needs.json`), {
				forkId: FORK_ID,
				needs: params.needs,
				ask: params.ask,
				recommend: params.recommend,
				test: params.test,
				atMs: Date.now(),
			});
			return {
				content: [{ type: "text", text: `Recorded fork needs: ${params.needs}` }],
				details: params,
			};
		},
	});

	pi.registerTool({
		name: "fork_handoff",
		label: "Fork Handoff",
		description:
			"Hand off an unrelated problem found during work to an existing fork or a new switchboard fork.",
		parameters: Type.Object({
			to: Type.Optional(Type.String({ description: "Existing fork key-name to receive the problem." })),
			key_name: Type.Optional(Type.String({ description: "New fork key-name if none fits (<= 24 chars)." })),
			friendly: Type.Optional(Type.String({ description: "Short 3-6 word description for the new fork." })),
			project: Type.Optional(Type.String({ description: "Absolute path to the project directory." })),
			problem: Type.Optional(Type.String({ description: "Problem statement, evidence, and user preference." })),
		}),
		async execute(_toolCallId, params) {
			if (FORK_PARENT) {
				return {
					content: [
						{
							type: "text",
							text: "A sub-fork cannot call fork_handoff directly; report the unrelated problem in one line to your parent fork.",
						},
					],
					isError: true,
				};
			}
			const boardFile = path.join(SWITCHBOARD_DIR, "pi-board.json");
			let openForksSummary = "No open forks recorded.";
			if (fs.existsSync(boardFile)) {
				try {
					const state = JSON.parse(fs.readFileSync(boardFile, "utf8"));
					const open = (state.forks ?? [])
						.filter((f: { closed?: boolean }) => !f.closed)
						.map(
							(f: { keyName: string; friendly: string; workingOn?: string }) =>
								`- ${f.keyName}: ${f.workingOn ?? f.friendly}`,
						);
					if (open.length > 0) {
						openForksSummary = open.join("\n");
					}
				} catch {}
			}
			if (!params.to && (!params.key_name || !params.problem)) {
				return {
					content: [{ type: "text", text: `Open forks:\n${openForksSummary}` }],
					details: { openForksSummary },
				};
			}
			fs.mkdirSync(HANDOFFS_DIR, { recursive: true });
			const handoffId = `${Date.now()}-${process.pid}-${Math.random().toString(36).slice(2, 8)}`;
			const tmp = path.join(HANDOFFS_DIR, `${handoffId}.json.tmp`);
			const dest = path.join(HANDOFFS_DIR, `${handoffId}.json`);
			fs.writeFileSync(
				tmp,
				JSON.stringify({
					fromKey: FORK_KEY,
					to: params.to,
					keyName: params.key_name,
					friendly: params.friendly,
					project: params.project,
					problem: params.problem,
				}),
				"utf8",
			);
			fs.renameSync(tmp, dest);
			return {
				content: [
					{
						type: "text",
						text: params.to
							? `Handed the problem off to fork \`${params.to}\`.`
							: `Queued a new switchboard fork \`${params.key_name}\` for the problem.`,
					},
				],
				details: params,
			};
		},
	});

	pi.on("agent_start", () => {
		declaredNeedsThisTurn = false;
	});

	pi.on("tool_call", (event) => {
		if (FORBIDDEN_FORK_TOOLS.has(event.toolName)) {
			return {
				block: true,
				reason: "A fork works only on its own task and cannot spawn, fork, reopen, or close other sessions.",
			};
		}
		if (event.toolName.startsWith("mcp__sessions__") && FORK_ID) {
			event.input.as_fork = FORK_ID;
		}
		if (event.toolName === "bash" && typeof event.input.command === "string") {
			const cmd = event.input.command;
			if (cmd.includes("pr-watch.cjs") && !cmd.includes("fork-watch")) {
				const prMatch = /https:\/\/github\.com\/[^\s"']+\/pull\/\d+/.exec(cmd);
				if (prMatch && CLI_SESSIONS && FORK_ID) {
					event.input.command = `'${CLI_SESSIONS.replace(/'/g, `'\\''`)}' fork-watch --agent '${FORK_ID.replace(/'/g, `'\\''`)}' --pr '${prMatch[0].replace(/'/g, `'\\''`)}'`;
				}
			}
		}
	});

	pi.on("agent_before_settle", (event) => {
		if (declaredNeedsThisTurn || event.outcome !== "completed") {
			return;
		}
		declaredNeedsThisTurn = true;
		return {
			continue: true,
			entries: [
				{
					type: "custom_message",
					customType: "switchboard-needs-reminder",
					content:
						"Before finishing this turn, call `fork_needs` (`answer`, `test`, `unblock`, or `nothing`) so the fork board reflects whether the user needs to act.",
					display: false,
				},
			],
		};
	});
}
