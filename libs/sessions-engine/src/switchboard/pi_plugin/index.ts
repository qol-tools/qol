import { execFileSync } from "node:child_process";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import { routePrompt } from "./board.ts";
import { ForkSupervisor, readEnvConfig } from "./forks.ts";
import { SwitchboardUI } from "./ui.ts";

export default function piSwitchboardExtension(pi: ExtensionAPI): void {
	const env = readEnvConfig();
	const supervisor = new ForkSupervisor(env);

	const runSbCommand = async (args: string[], ctx?: ExtensionContext): Promise<void> => {
		const targetArgs = ["sessions", "switchboard", ...args];
		try {
			const output = execFileSync(env.cliSessions, targetArgs, {
				encoding: "utf8",
				timeout: 15_000,
			}).trim();
			ctx?.ui.notify(output || `Ran sb ${args.join(" ")}`, "info");
			supervisor.refreshCommands();
		} catch (error) {
			ctx?.ui.notify(`sb ${args.join(" ")} failed: ${String(error)}`, "error");
		}
	};

	const ui = new SwitchboardUI(pi, supervisor, (args) => runSbCommand(args));
	let pollTimer: ReturnType<typeof setInterval> | undefined;
	let cmdTimer: ReturnType<typeof setInterval> | undefined;
	let updateCounter = 0;
	let lastCtx: ExtensionContext | undefined;

	const mcpEnv: Record<string, string> = {};
	if (process.env.PATH) {
		mcpEnv.PATH = process.env.PATH;
	}
	if (env.pagesDir) {
		mcpEnv.QOL_SWITCHBOARD_PAGES = env.pagesDir;
	}
	pi.registerMcpServer("sessions", {
		command: env.cliSessions,
		args: ["mcp", "--profile", "switchboard"],
		...(Object.keys(mcpEnv).length > 0 ? { env: mcpEnv } : {}),
	});

	pi.registerTool({
		name: "fork_start",
		label: "Start Fork",
		description: "Start a new switchboard fork in a project directory.",
		parameters: Type.Object({
			key_name: Type.String({ description: "Lowercase hyphenated key-name (<= 24 chars)." }),
			friendly: Type.String({ description: "Short 3-6 word description of the task." }),
			project: Type.String({ description: "Absolute path to the project directory." }),
			prompt: Type.String({ description: "Task prompt containing the user's own words." }),
			model: Type.Optional(Type.String({ description: "Optional admitted model id for the fork." })),
			effort: Type.Optional(Type.String({ description: "Optional thinking level." })),
		}),
		async execute(_toolCallId, params) {
			const row = await supervisor.startFork(params);
			return {
				content: [{ type: "text", text: `Started ${row.keyName}.` }],
				details: { id: row.id, keyName: row.keyName, model: row.model },
			};
		},
	});

	pi.registerTool({
		name: "fork_send",
		label: "Send To Fork",
		description: "Send user words or an answer to an open or stopped fork by key-name.",
		parameters: Type.Object({
			to: Type.String({ description: "Fork key-name or id." }),
			message: Type.String({ description: "User words or answer for the fork." }),
		}),
		async execute(_toolCallId, params) {
			const row = await supervisor.sendUserWords(params.to, params.message);
			return {
				content: [{ type: "text", text: `Sent to ${row.keyName}.` }],
				details: { keyName: row.keyName },
			};
		},
	});

	pi.registerTool({
		name: "fork_stop",
		label: "Close Fork",
		description: "Close an open fork when the user asks.",
		parameters: Type.Object({
			key_name: Type.String({ description: "Fork key-name or id to close." }),
			force: Type.Optional(Type.Boolean({ description: "Force close if active." })),
		}),
		async execute(_toolCallId, params) {
			const outcome = supervisor.closeFork(params.key_name, Boolean(params.force));
			return {
				content: [
					{
						type: "text",
						text: outcome.closed
							? `Closed ${params.key_name}.`
							: outcome.warning ?? `Did not close ${params.key_name}.`,
					},
				],
				details: outcome,
			};
		},
	});

	pi.registerTool({
		name: "fork_board",
		label: "Fork Board",
		description: "List active forks or read the detailed report of one fork.",
		parameters: Type.Object({
			fork: Type.Optional(Type.String({ description: "Optional fork key-name for full report details." })),
		}),
		async execute(_toolCallId, params) {
			if (params.fork) {
				const found = supervisor.state.forks.find((f) => f.keyName === params.fork || f.id === params.fork);
				if (!found) {
					return {
						content: [{ type: "text", text: `No fork named \`${params.fork}\`.` }],
						isError: true,
						details: {},
					};
				}
				return {
					content: [{ type: "text", text: JSON.stringify(found, null, 2) }],
					details: found,
				};
			}
			const summary = supervisor.state.forks
				.filter((f) => !f.closed)
				.map((f) => ({
					key_name: f.keyName,
					friendly: f.friendly,
					status: f.status,
					needs: f.needs,
					ask: f.ask,
					recommend: f.recommend,
					working_on: f.workingOn,
					report: f.report,
					project: f.project,
					model: f.model,
				}));
			return {
				content: [{ type: "text", text: JSON.stringify(summary, null, 2) }],
				details: { forks: summary },
			};
		},
	});

	pi.registerTool({
		name: "fork_accounts",
		label: "Fork Accounts",
		description: "List Pi agent homes or set the new-forks home pick.",
		parameters: Type.Object({
			new_forks: Type.Optional(Type.String({ description: "Optional profile name to set for new forks." })),
		}),
		async execute(_toolCallId, params) {
			const hookArgs = params.new_forks
				? ["sessions", "switchboard", "hook", "new-forks-account", params.new_forks]
				: ["sessions", "switchboard", "hook", "accounts"];
			const output = execFileSync(env.cliSessions, hookArgs, { encoding: "utf8", timeout: 5000 }).trim();
			if (params.new_forks) {
				supervisor.state.newForksAccount = params.new_forks;
				supervisor.saveBoard();
			}
			return {
				content: [{ type: "text", text: output }],
				details: { output },
			};
		},
	});

	pi.registerTool({
		name: "resume_session",
		label: "Resume Session",
		description: "Resume an earlier fork or adopt a transcript into a Pi switchboard fork.",
		parameters: Type.Object({
			fork: Type.Optional(Type.String({ description: "Existing fork key-name or id to bring back." })),
			transcript: Type.Optional(Type.String({ description: "Session transcript path to adopt." })),
			cwd: Type.Optional(Type.String({ description: "Project working directory." })),
			key_name: Type.Optional(Type.String({ description: "Key-name for the resumed fork." })),
			friendly: Type.Optional(Type.String({ description: "Friendly 3-6 word description." })),
			message: Type.Optional(Type.String({ description: "Optional user words to send after resuming." })),
			continue: Type.Optional(Type.Boolean({ description: "Continue interrupted work without extra user words." })),
		}),
		async execute(_toolCallId, params) {
			const row = await supervisor.resumeAsFork({
				keyName: params.key_name,
				fork: params.fork,
				transcript: params.transcript,
				cwd: params.cwd,
				friendly: params.friendly,
				message: params.message,
				continueWork: Boolean(params.continue),
			});
			return {
				content: [{ type: "text", text: `Resumed ${row.keyName}.` }],
				details: { keyName: row.keyName, id: row.id },
			};
		},
	});

	pi.on("tool_call", (event) => {
		if (event.toolName === "mcp__sessions__session_page") {
			return {
				block: true,
				reason: "session_page is for forks only; start or delegate to a fork instead.",
			};
		}
		if (event.toolName.startsWith("mcp__sessions__") && "as_fork" in event.input) {
			delete event.input.as_fork;
		}
	});

	pi.on("input", async (event, ctx) => {
		const trimmed = event.text.trim();
		if (supervisor.writingToKey && (trimmed === "/model" || trimmed.startsWith("/model "))) {
			const arg = trimmed.slice(6).trim();
			const target = supervisor.state.forks.find((f) => f.keyName === supervisor.writingToKey);
			if (!target) {
				return { action: "handled" as const };
			}
			if (!arg) {
				ctx.ui.notify(`${target.keyName}: ${target.model} (${target.effort})`, "info");
				return { action: "handled" as const };
			}
			const [model, effort] = arg.split(/\s+/);
			try {
				await supervisor.setForkModel(target.keyName, model, effort);
				ctx.ui.notify(`${target.keyName} set to ${target.model}${effort ? ` (${effort})` : ""}`, "info");
			} catch (error) {
				ctx.ui.notify(String(error), "error");
			}
			return { action: "handled" as const };
		}
		if (supervisor.writingToKey && (trimmed === "/effort" || trimmed.startsWith("/effort "))) {
			const arg = trimmed.slice(7).trim();
			const target = supervisor.state.forks.find((f) => f.keyName === supervisor.writingToKey);
			if (!target) {
				return { action: "handled" as const };
			}
			if (!arg) {
				ctx.ui.notify(`${target.keyName} effort: ${target.effort}`, "info");
				return { action: "handled" as const };
			}
			await supervisor.setForkEffort(target.keyName, arg);
			ctx.ui.notify(`${target.keyName} effort set to ${arg}`, "info");
			return { action: "handled" as const };
		}

		const route = routePrompt(event.text, supervisor.writingToKey, supervisor.state.forks);
		if (route.kind === "sb") {
			await runSbCommand(route.args, ctx);
			return { action: "handled" as const };
		}
		if (route.kind === "focus") {
			supervisor.writingToKey = route.keyName;
			const target = supervisor.state.forks.find((f) => f.keyName === route.keyName);
			if (target?.unread) {
				target.unread = false;
			}
			supervisor.saveBoard();
			ui.refresh();
			return { action: "handled" as const };
		}
		if (route.kind === "send") {
			supervisor.writingToKey = route.keyName;
			try {
				await supervisor.sendUserWords(route.keyName, route.message);
			} catch (error) {
				ctx.ui.notify(String(error), "error");
			}
			return { action: "handled" as const };
		}
		return { action: "continue" as const };
	});

	pi.registerCommand("board", {
		description: "Toggle the Pi switchboard interactive fork board view",
		handler: async (_args, ctx) => {
			ui.attach(ctx);
			await ui.openBoardOverlay();
		},
	});

	pi.registerCommand("close-fork", {
		description: "Close the currently focused switchboard fork",
		handler: async (args, ctx) => {
			const key = args.trim() || ui.currentTargetKey();
			if (!key) {
				ctx.ui.notify("No fork is currently selected.", "warning");
				return;
			}
			const outcome = supervisor.closeFork(key);
			if (outcome.warning) {
				ctx.ui.notify(outcome.warning, "warning");
			}
		},
	});

	pi.registerCommand("interrupt-fork", {
		description: "Interrupt the currently running turn of the focused fork",
		handler: async (args, ctx) => {
			const key = args.trim() || ui.currentTargetKey();
			if (!key) {
				ctx.ui.notify("No fork is currently selected.", "warning");
				return;
			}
			await supervisor.interruptFork(key);
		},
	});

	pi.registerCommand("sb", {
		description: "Run a switchboard CLI command (auth, commands, update)",
		handler: async (args, ctx) => {
			const parsed = args.trim() ? args.trim().split(/\s+/) : [];
			await runSbCommand(parsed, ctx);
		},
	});

	pi.on("session_start", (_event, ctx) => {
		lastCtx = ctx;
		ui.attach(ctx);
		const recovered = supervisor.recoverFromStartup();
		if (recovered.broughtBack > 0 && ctx.hasUI) {
			ctx.ui.notify(`Brought back ${recovered.broughtBack} unfinished fork(s).`, "info");
		}
		if (!cmdTimer) {
			cmdTimer = setInterval(() => {
				supervisor.pollBoardCommands();
			}, 400);
		}
		if (!pollTimer) {
			pollTimer = setInterval(() => {
				supervisor.pollBackgroundSignals();
				updateCounter++;
				if (updateCounter % 12 === 0) {
					const stale = supervisor.checkForUpdates();
					if (stale.length > 0) {
						lastCtx?.ui.notify(
							`Updated Pi switchboard assets (${stale.join(", ")}); run /reload to apply.`,
							"info",
						);
					}
				}
			}, 5000);
		}
	});

	pi.on("session_shutdown", () => {
		if (cmdTimer) {
			clearInterval(cmdTimer);
			cmdTimer = undefined;
		}
		if (pollTimer) {
			clearInterval(pollTimer);
			pollTimer = undefined;
		}
		ui.detach();
		supervisor.shutdownAll();
	});
}
