import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import {
	type BoardState,
	type CommandNode,
	countBucketForTool,
	emptyBoard,
	extractPrUrls,
	firstSentence,
	type ForkNeedKind,
	type ForkRow,
	HANDOFF_PREFIX,
	PEER_MESSAGE_PREFIX,
	resolveForkByQuery,
	sanitizeBoardState,
	validateKeyName,
	validateSubforkWord,
} from "./board.ts";

export interface SwitchboardEnv {
	cliSessions: string;
	switchboardDir: string;
	extensionDir: string;
	sessionsDir: string;
	defaultModel: string;
	defaultEffort: string;
	admittedModels: string[];
	projects: string[];
	watchesDir?: string;
	knocksDir?: string;
	pagesDir?: string;
}

export interface PageChecklistItem {
	id: string;
	label: string;
	checked?: boolean;
	state?: string;
	note?: string;
}

export interface ForkPageData {
	title?: string;
	summary?: string;
	items?: PageChecklistItem[];
	actions?: string[];
}

interface PendingRpc {
	resolve: (data: unknown) => void;
	reject: (err: Error) => void;
}

interface LiveWorker {
	child: ChildProcess;
	buffer: string;
	nextSeq: number;
	pending: Map<string, PendingRpc>;
	ready: boolean;
}

const MAX_TRANSCRIPT_MESSAGES = 40;
const MAX_RECENT_TOOLS = 4;

const FORK_SYSTEM_PROMPT = [
	"You are a fork: an interactive Pi worker session owned by the switchboard.",
	"You work end to end on one task in the project directory on your `Project:` line.",
	"Read before editing, verify before claiming, and report failures faithfully.",
	"Before starting work (and whenever the user changes the task), call `fork_task(working_on, done_when)`.",
	"Before ending EVERY turn, call `fork_needs(needs, ask?, recommend?, test?)` as your final tool call (`answer`, `test`, `unblock`, or `nothing`).",
	"If you discover an unrelated problem outside your task, do NOT fix it yourself: report it in one line and once the user agrees call `fork_handoff`.",
	"When the user needs to run manual verification steps or answer interactive checklist items, publish them via `session_page`.",
	"Start your final response with one plain sentence under 80 characters stating what happened or what you need.",
].join(" ");

export function readEnvConfig(): SwitchboardEnv {
	const parseList = (raw: string | undefined): string[] => {
		if (!raw) {
			return [];
		}
		try {
			const parsed = JSON.parse(raw);
			return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
		} catch {
			return [];
		}
	};
	const switchboardDir = process.env.QOL_SWITCHBOARD_DIR ?? path.join(process.cwd());
	return {
		cliSessions: process.env.QOL_CLI_SESSIONS ?? "qol-cli-sessions",
		switchboardDir,
		extensionDir: path.join(switchboardDir, "pi-extension"),
		sessionsDir: path.join(switchboardDir, "pi-sessions"),
		defaultModel: parseList(process.env.QOL_SWITCHBOARD_MODELS)[0] ?? "deepseek-flash",
		defaultEffort: "medium",
		admittedModels: parseList(process.env.QOL_SWITCHBOARD_MODELS),
		projects: parseList(process.env.QOL_SWITCHBOARD_PROJECTS),
		watchesDir: process.env.QOL_SWITCHBOARD_WATCHES || undefined,
		knocksDir: process.env.QOL_SWITCHBOARD_KNOCKS || undefined,
		pagesDir: process.env.QOL_SWITCHBOARD_PAGES || undefined,
	};
}

export class ForkSupervisor {
	readonly env: SwitchboardEnv;
	state: BoardState;
	private readonly boardFile: string;
	private readonly boardCmdFile: string;
	private readonly forkStateDir: string;
	private readonly handoffsDir: string;
	private readonly forkRoleFile: string;
	private readonly workers = new Map<string, LiveWorker>();
	private readonly listeners = new Set<() => void>();
	private readonly closeConfirm = new Map<string, number>();
	private readonly startedAtMs = Date.now();
	private closedHandled = false;
	public commandStatus = "pi";
	public commandTree: CommandNode[] = [];
	public writingToKey: string | undefined;
	public selectedForkId: string | undefined;

	constructor(env: SwitchboardEnv) {
		this.env = env;
		this.boardFile = path.join(env.switchboardDir, "pi-board.json");
		this.boardCmdFile = path.join(env.switchboardDir, "pi-board-cmd.json");
		this.forkStateDir = path.join(env.switchboardDir, "pi-fork-states");
		this.handoffsDir = path.join(env.switchboardDir, "pi-handoffs");
		this.forkRoleFile = path.join(env.switchboardDir, "pi-fork-role.md");
		fs.mkdirSync(env.switchboardDir, { recursive: true });
		fs.mkdirSync(env.sessionsDir, { recursive: true });
		fs.mkdirSync(this.forkStateDir, { recursive: true });
		fs.mkdirSync(this.handoffsDir, { recursive: true });
		fs.writeFileSync(this.forkRoleFile, FORK_SYSTEM_PROMPT, "utf8");
		this.state = this.loadBoard();
		this.writingToKey = this.state.writingToKey;
		this.refreshCommands();
	}

	onChange(listener: () => void): () => void {
		this.listeners.add(listener);
		return () => {
			this.listeners.delete(listener);
		};
	}

	private emitChange(): void {
		for (const listener of this.listeners) {
			try {
				listener();
			} catch {}
		}
	}

	private loadBoard(): BoardState {
		if (!fs.existsSync(this.boardFile)) {
			return emptyBoard();
		}
		try {
			const parsed = JSON.parse(fs.readFileSync(this.boardFile, "utf8")) as Partial<BoardState>;
			const { state, removed } = sanitizeBoardState(parsed);
			if (removed > 0) {
				const tmp = `${this.boardFile}.tmp.${process.pid}`;
				fs.writeFileSync(tmp, JSON.stringify(state, null, 2), "utf8");
				fs.renameSync(tmp, this.boardFile);
			}
			return state;
		} catch {
			return emptyBoard();
		}
	}

	saveBoard(): void {
		this.state.writingToKey = this.writingToKey;
		const tmp = `${this.boardFile}.tmp.${process.pid}`;
		fs.writeFileSync(tmp, JSON.stringify(this.state, null, 2), "utf8");
		fs.renameSync(tmp, this.boardFile);
	}

	refreshCommands(): void {
		try {
			const out = execFileSync(this.env.cliSessions, ["sessions", "switchboard", "commands"], {
				encoding: "utf8",
				timeout: 5000,
			}).trim();
			if (out) {
				const parsed = JSON.parse(out) as { status?: string; commands?: CommandNode[] };
				if (parsed.status) {
					this.commandStatus = parsed.status;
				}
				if (Array.isArray(parsed.commands)) {
					this.commandTree = parsed.commands;
				}
			}
		} catch {}
	}

	checkForUpdates(): string[] {
		try {
			const out = execFileSync(this.env.cliSessions, ["sessions", "switchboard", "update"], {
				encoding: "utf8",
				timeout: 8000,
			}).trim();
			if (!out) {
				return [];
			}
			const parsed = JSON.parse(out) as { stale?: string[] };
			return Array.isArray(parsed.stale) ? parsed.stale : [];
		} catch {
			return [];
		}
	}

	admitModel(model: string): string {
		const out = execFileSync(
			this.env.cliSessions,
			["sessions", "switchboard", "hook", "admit-model", model],
			{ encoding: "utf8", timeout: 5000 },
		).trim();
		const parsed = JSON.parse(out) as { model?: string; refused?: string };
		if (parsed.refused) {
			throw new Error(parsed.refused);
		}
		if (!parsed.model) {
			throw new Error(`model \`${model}\` was refused`);
		}
		return parsed.model;
	}

	runRecord(args: string[]): string | null {
		try {
			return execFileSync(this.env.cliSessions, ["sessions", "record", ...args], {
				encoding: "utf8",
				timeout: 5000,
			}).trim();
		} catch {
			return null;
		}
	}

	private claimRecordForFork(row: ForkRow): void {
		if (!row.parentId) {
			this.runRecord([
				"claim",
				"--key",
				row.keyName,
				"--description",
				row.friendly,
				"--project",
				row.project,
			]);
		}
		this.runRecord([
			"part",
			row.keyName,
			"--agent",
			row.id,
			"--transcript",
			row.sessionFile,
			"--tool",
			"pi",
			...(row.model ? ["--model", row.model] : []),
		]);
	}

	recoverFromStartup(): { broughtBack: number } {
		let broughtBack = 0;
		for (const row of this.state.forks) {
			if (row.closed) {
				continue;
			}
			const unfinished =
				row.status === "working" ||
				row.status === "stopped mid-turn" ||
				row.needs === "answer" ||
				row.needs === "unblock" ||
				row.watchUrls.length > 0;
			if (row.status === "working") {
				row.status = "stopped mid-turn";
				this.ensureWorkerStarted(row);
				this.sendToWorker(row, "continue", false).catch(() => {});
				broughtBack++;
			} else if (unfinished && !row.parentId) {
				this.ensureWorkerStarted(row);
				broughtBack++;
			}
		}
		if (broughtBack > 0) {
			this.saveBoard();
			this.emitChange();
		}
		return { broughtBack };
	}

	async startFork(opts: {
		keyName: string;
		friendly: string;
		project: string;
		prompt: string;
		model?: string;
		effort?: string;
		parentId?: string;
		subforkWord?: string;
	}): Promise<ForkRow> {
		if (opts.parentId) {
			const wordErr = validateSubforkWord(opts.subforkWord ?? "");
			if (wordErr) {
				throw new Error(wordErr);
			}
		} else {
			const keyErr = validateKeyName(opts.keyName);
			if (keyErr) {
				throw new Error(keyErr);
			}
		}
		const existing = this.state.forks.find((f) => f.keyName === opts.keyName && !f.closed);
		if (existing) {
			throw new Error(`fork \`${opts.keyName}\` is already open`);
		}
		const projectDir = path.resolve(opts.project);
		if (!fs.existsSync(projectDir)) {
			throw new Error(`project folder does not exist: ${projectDir}`);
		}
		const model = opts.model ? this.admitModel(opts.model) : this.env.defaultModel;
		const effort = opts.effort ?? this.env.defaultEffort;
		const id = `pi-${crypto.randomBytes(6).toString("hex")}`;
		const sessionFile = path.join(this.env.sessionsDir, `${id}.jsonl`);
		const row: ForkRow = {
			id,
			keyName: opts.keyName.trim(),
			parentId: opts.parentId,
			subforkWord: opts.subforkWord,
			friendly: opts.friendly.trim(),
			project: projectDir,
			sessionFile,
			model,
			effort,
			account: this.state.newForksAccount,
			needs: "nothing",
			status: "working",
			doing: "starting…",
			unread: false,
			closed: false,
			lastActiveMs: Date.now(),
			tokensUsed: 0,
			prs: [],
			recentTools: [],
			toolCounts: {},
			messages: [],
			watchUrls: [],
		};
		this.state.forks.push(row);
		this.saveBoard();
		this.claimRecordForFork(row);
		this.ensureWorkerStarted(row);
		const header = opts.parentId
			? `Project: ${projectDir}\nLauncher: ${opts.parentId}\n\n${opts.prompt}`
			: `Project: ${projectDir}\nLauncher: switchboard\n\n${opts.prompt}`;
		this.pushMessage(row, "user", opts.prompt);
		await this.sendToWorker(row, header, true);
		this.emitChange();
		return row;
	}

	async resumeAsFork(opts: {
		keyName?: string;
		fork?: string;
		transcript?: string;
		cwd?: string;
		friendly?: string;
		message?: string;
		continueWork?: boolean;
	}): Promise<ForkRow> {
		if (opts.fork) {
			const existing = resolveForkByQuery(this.state, opts.fork);
			if (!existing) {
				throw new Error(`unknown fork \`${opts.fork}\``);
			}
			existing.closed = false;
			existing.closedAtMs = undefined;
			this.ensureWorkerStarted(existing);
			if (opts.message) {
				await this.sendUserWords(existing.keyName, opts.message);
			} else if (opts.continueWork) {
				await this.sendToWorker(existing, "continue", true);
			}
			this.saveBoard();
			this.emitChange();
			return existing;
		}
		if (!opts.transcript) {
			throw new Error("resume_session requires either `fork` or `transcript`");
		}
		const already = this.state.forks.find(
			(f) => !f.closed && path.resolve(f.sessionFile) === path.resolve(opts.transcript!),
		);
		if (already) {
			this.ensureWorkerStarted(already);
			if (opts.message) {
				await this.sendUserWords(already.keyName, opts.message);
			}
			return already;
		}
		const keyName = (opts.keyName ?? `resumed-${Date.now().toString(36)}`).slice(0, 24);
		const projectDir = path.resolve(opts.cwd ?? this.env.projects[0] ?? process.cwd());
		const id = `pi-${crypto.randomBytes(6).toString("hex")}`;
		const sessionFile = path.join(this.env.sessionsDir, `${id}.jsonl`);
		execFileSync(
			this.env.cliSessions,
			[
				"sessions",
				"switchboard",
				"hook",
				"adopt",
				"--transcript",
				opts.transcript,
				"--dest",
				sessionFile,
				"--cwd",
				projectDir,
				"--id",
				id,
				"--name",
				keyName,
			],
			{ encoding: "utf8", timeout: 10000 },
		);
		const row: ForkRow = {
			id,
			keyName,
			friendly: (opts.friendly ?? "resumed session").trim(),
			project: projectDir,
			sessionFile,
			model: this.env.defaultModel,
			effort: this.env.defaultEffort,
			account: this.state.newForksAccount,
			needs: "nothing",
			status: opts.message || opts.continueWork ? "working" : "idle",
			unread: false,
			closed: false,
			lastActiveMs: Date.now(),
			tokensUsed: 0,
			prs: [],
			recentTools: [],
			toolCounts: {},
			messages: [],
			watchUrls: [],
		};
		this.state.forks.push(row);
		this.saveBoard();
		this.claimRecordForFork(row);
		this.ensureWorkerStarted(row);
		if (opts.message) {
			this.pushMessage(row, "user", opts.message);
			await this.sendToWorker(row, `${HANDOFF_PREFIX}\n${opts.message}`, true);
		} else if (opts.continueWork) {
			await this.sendToWorker(row, "continue", true);
		}
		this.emitChange();
		return row;
	}

	async sendUserWords(forkQuery: string, words: string): Promise<ForkRow> {
		const row = resolveForkByQuery(this.state, forkQuery);
		if (!row) {
			throw new Error(`unknown fork \`${forkQuery}\``);
		}
		row.closed = false;
		row.needs = "nothing";
		row.ask = undefined;
		row.recommend = undefined;
		row.unread = false;
		row.lastActiveMs = Date.now();
		this.pushMessage(row, "user", words);
		this.saveBoard();
		this.ensureWorkerStarted(row);
		await this.sendToWorker(row, `${HANDOFF_PREFIX}\n${words}`, false);
		this.emitChange();
		return row;
	}

	async setForkModel(forkQuery: string, model: string, effort?: string): Promise<ForkRow> {
		const row = resolveForkByQuery(this.state, forkQuery);
		if (!row) {
			throw new Error(`unknown fork \`${forkQuery}\``);
		}
		const admitted = this.admitModel(model);
		row.model = admitted;
		if (effort) {
			row.effort = effort;
		}
		const worker = this.workers.get(row.id);
		if (worker) {
			await this.rpcRequest(worker, {
				type: "set_model",
				model: admitted,
			}).catch(() => {});
			if (effort) {
				await this.rpcRequest(worker, {
					type: "set_thinking_level",
					level: effort,
				}).catch(() => {});
			}
		}
		this.saveBoard();
		this.emitChange();
		return row;
	}

	async setForkEffort(forkQuery: string, effort: string): Promise<ForkRow> {
		const row = resolveForkByQuery(this.state, forkQuery);
		if (!row) {
			throw new Error(`unknown fork \`${forkQuery}\``);
		}
		row.effort = effort;
		const worker = this.workers.get(row.id);
		if (worker) {
			await this.rpcRequest(worker, {
				type: "set_thinking_level",
				level: effort,
			}).catch(() => {});
		}
		this.saveBoard();
		this.emitChange();
		return row;
	}

	async interruptFork(forkQuery: string): Promise<ForkRow> {
		const row = resolveForkByQuery(this.state, forkQuery);
		if (!row) {
			throw new Error(`unknown fork \`${forkQuery}\``);
		}
		const worker = this.workers.get(row.id);
		if (worker) {
			await this.rpcRequest(worker, { type: "abort" }).catch(() => {});
		}
		row.status = "idle";
		row.doing = undefined;
		this.saveBoard();
		this.emitChange();
		return row;
	}

	closeFork(forkQuery: string, force = false): { closed: boolean; warning?: string } {
		const row = resolveForkByQuery(this.state, forkQuery);
		if (!row) {
			throw new Error(`unknown fork \`${forkQuery}\``);
		}
		const busy =
			row.status === "working" ||
			row.watchUrls.length > 0 ||
			this.state.forks.some(
				(c) => c.parentId === row.id && !c.closed && (c.status === "working" || c.watchUrls.length > 0),
			);
		if (busy && !force) {
			const prev = this.closeConfirm.get(row.id) ?? 0;
			const now = Date.now();
			if (now - prev > 10_000) {
				this.closeConfirm.set(row.id, now);
				return {
					closed: false,
					warning: `\`${row.keyName}\` is still active; run close again within 10s to force close.`,
				};
			}
		}
		this.closeConfirm.delete(row.id);
		const targets = [
			row,
			...this.state.forks.filter((c) => c.parentId === row.id && !c.closed),
		];
		for (const target of targets) {
			target.closed = true;
			target.closedAtMs = Date.now();
			target.status = "idle";
			target.doing = undefined;
			this.stopWorker(target.id);
			if (!target.parentId) {
				this.runRecord(["done", target.keyName]);
			}
			this.state.closedOrder = this.state.closedOrder.filter((id) => id !== target.id);
			this.state.closedOrder.push(target.id);
		}
		if (this.writingToKey === row.keyName) {
			this.writingToKey = undefined;
		}
		this.saveBoard();
		this.emitChange();
		return { closed: true };
	}

	dismissMidTurn(forkQuery: string): void {
		const row = resolveForkByQuery(this.state, forkQuery);
		if (!row) {
			return;
		}
		row.status = "idle";
		row.doing = undefined;
		this.saveBoard();
		this.emitChange();
	}

	reopenClosedFork(id: string): ForkRow {
		const row = resolveForkByQuery(this.state, id);
		if (!row) {
			throw new Error(`unknown fork \`${id}\``);
		}
		row.closed = false;
		row.closedAtMs = undefined;
		row.lastActiveMs = Date.now();
		this.state.closedOrder = this.state.closedOrder.filter((x) => x !== row.id);
		this.saveBoard();
		this.ensureWorkerStarted(row);
		this.emitChange();
		return row;
	}

	readForkPage(forkId: string): ForkPageData | null {
		if (!this.env.pagesDir) {
			return null;
		}
		const candidate = path.join(this.env.pagesDir, `${forkId}.json`);
		if (!fs.existsSync(candidate)) {
			return null;
		}
		try {
			return JSON.parse(fs.readFileSync(candidate, "utf8")) as ForkPageData;
		} catch {
			return null;
		}
	}

	pollBoardCommands(): boolean {
		if (!fs.existsSync(this.boardCmdFile)) {
			return false;
		}
		const claimed = `${this.boardCmdFile}.processing.${process.pid}.${Date.now()}`;
		try {
			fs.renameSync(this.boardCmdFile, claimed);
		} catch {
			return false;
		}
		let raw = "";
		try {
			raw = fs.readFileSync(claimed, "utf8");
		} catch {
			return false;
		} finally {
			try {
				fs.unlinkSync(claimed);
			} catch {}
		}
		let parsed: unknown;
		try {
			parsed = JSON.parse(raw);
		} catch {
			return false;
		}
		const commands = Array.isArray(parsed) ? parsed : parsed && typeof parsed === "object" ? [parsed] : [];
		let changed = false;
		for (const item of commands) {
			if (!item || typeof item !== "object") {
				continue;
			}
			const cmd = item as { action?: string; keyName?: string; force?: boolean };
			if (cmd.action === "focus") {
				if (!cmd.keyName || cmd.keyName === "switchboard") {
					if (this.writingToKey !== undefined) {
						this.writingToKey = undefined;
						changed = true;
					}
				} else {
					const row = resolveForkByQuery(this.state, cmd.keyName);
					if (row && !row.closed) {
						this.writingToKey = row.keyName;
						if (row.unread) {
							row.unread = false;
						}
						changed = true;
					}
				}
			} else if (cmd.action === "close" && cmd.keyName) {
				try {
					this.closeFork(cmd.keyName, Boolean(cmd.force));
					changed = true;
				} catch {}
			} else if (cmd.action === "interrupt" && cmd.keyName) {
				this.interruptFork(cmd.keyName).catch(() => {});
				changed = true;
			}
		}
		if (changed) {
			this.saveBoard();
			this.emitChange();
		}
		return changed;
	}

	pollBackgroundSignals(): void {
		this.pollBoardCommands();
		let changed = false;
		for (const row of this.state.forks) {
			const taskPath = path.join(this.forkStateDir, `${row.id}.task.json`);
			if (fs.existsSync(taskPath)) {
				try {
					const data = JSON.parse(fs.readFileSync(taskPath, "utf8")) as {
						working_on?: string;
						done_when?: string;
					};
					if (data.working_on && data.working_on !== row.workingOn) {
						row.workingOn = data.working_on;
						changed = true;
					}
					if (data.done_when && data.done_when !== row.doneWhen) {
						row.doneWhen = data.done_when;
						changed = true;
					}
					fs.unlinkSync(taskPath);
				} catch {}
			}
			const needsPath = path.join(this.forkStateDir, `${row.id}.needs.json`);
			if (fs.existsSync(needsPath)) {
				try {
					const data = JSON.parse(fs.readFileSync(needsPath, "utf8")) as {
						needs?: ForkNeedKind;
						ask?: string;
						recommend?: string;
						test?: string;
					};
					if (data.needs) {
						row.needs = data.needs;
						row.ask = data.ask;
						row.recommend = data.recommend;
						if (data.needs === "test") {
							row.testNote = data.ask || data.test;
						} else if (data.test) {
							row.testNote = data.test;
						} else {
							row.testNote = undefined;
						}
						changed = true;
					}
					fs.unlinkSync(needsPath);
				} catch {}
			}
		}
		if (fs.existsSync(this.handoffsDir)) {
			for (const entry of fs.readdirSync(this.handoffsDir)) {
				if (!entry.endsWith(".json") || entry.endsWith(".tmp")) {
					continue;
				}
				const full = path.join(this.handoffsDir, entry);
				try {
					const req = JSON.parse(fs.readFileSync(full, "utf8")) as {
						fromKey?: string;
						to?: string;
						keyName?: string;
						friendly?: string;
						project?: string;
						problem?: string;
					};
					fs.unlinkSync(full);
					const note = `The fork ${req.fromKey ?? "unknown"} ran into the problem below:\n\n${req.problem ?? ""}`;
					if (req.to) {
						this.sendUserWords(req.to, note).catch(() => {});
					} else if (req.keyName && req.project) {
						this.startFork({
							keyName: req.keyName,
							friendly: req.friendly ?? "handed off task",
							project: req.project,
							prompt: note,
						}).catch(() => {});
					}
				} catch {}
			}
		}
		if (this.pollKnocks()) {
			changed = true;
		}
		if (changed) {
			this.saveBoard();
			this.emitChange();
		}
	}

	private pollKnocks(): boolean {
		let changed = false;
		for (const row of this.state.forks) {
			if (row.closed) {
				continue;
			}
			const mail = this.runRecord(["mail", row.keyName]);
			if (!mail) {
				continue;
			}
			try {
				const parsed = JSON.parse(mail) as { messages?: Array<{ from?: string; text?: string }> };
				if (Array.isArray(parsed.messages) && parsed.messages.length > 0) {
					const combined = parsed.messages
						.map((m) => `${PEER_MESSAGE_PREFIX}${m.from ?? "session"}: ${m.text ?? ""}`)
						.join("\n\n");
					this.ensureWorkerStarted(row);
					this.sendToWorker(row, combined, false).catch(() => {});
					changed = true;
				}
			} catch {}
		}
		return changed;
	}

	private ensureWorkerStarted(row: ForkRow): LiveWorker {
		const existing = this.workers.get(row.id);
		if (existing) {
			return existing;
		}
		const workerExt = path.join(this.env.extensionDir, "fork-worker.ts");
		const args = [
			"--mode",
			"rpc",
			"--session",
			row.sessionFile,
			"--no-extensions",
			"--extension",
			workerExt,
			"--append-system-prompt",
			this.forkRoleFile,
			"--model",
			row.model,
			"--thinking",
			row.effort,
		];
		const child = spawn("pi", args, {
			cwd: row.project,
			stdio: ["pipe", "pipe", "pipe"],
			env: {
				...process.env,
				QOL_FORK_ID: row.id,
				QOL_FORK_KEY: row.keyName,
				QOL_FORK_PARENT: row.parentId ?? "",
				QOL_FORK_PROJECT: row.project,
				QOL_CLI_SESSIONS: this.env.cliSessions,
				QOL_SWITCHBOARD_DIR: this.env.switchboardDir,
			},
		});
		const worker: LiveWorker = {
			child,
			buffer: "",
			nextSeq: 1,
			pending: new Map(),
			ready: true,
		};
		this.workers.set(row.id, worker);
		child.stdout?.setEncoding("utf8");
		child.stdout?.on("data", (chunk: string) => {
			worker.buffer += chunk;
			while (true) {
				const nl = worker.buffer.indexOf("\n");
				if (nl === -1) {
					break;
				}
				const line = worker.buffer.slice(0, nl).replace(/\r$/, "");
				worker.buffer = worker.buffer.slice(nl + 1);
				if (line.trim().length > 0) {
					this.handleWorkerLine(row.id, worker, line);
				}
			}
		});
		child.on("exit", () => {
			this.workers.delete(row.id);
			for (const entry of worker.pending.values()) {
				entry.reject(new Error(`fork worker ${row.keyName} exited`));
			}
			worker.pending.clear();
			const current = resolveForkByQuery(this.state, row.id);
			if (current && !current.closed && current.status === "working" && !this.closedHandled) {
				current.status = "stopped mid-turn";
				current.doing = undefined;
				this.saveBoard();
				this.emitChange();
			}
		});
		return worker;
	}

	private stopWorker(forkId: string): void {
		const worker = this.workers.get(forkId);
		if (!worker) {
			return;
		}
		this.workers.delete(forkId);
		try {
			worker.child.kill("SIGTERM");
		} catch {}
	}

	shutdownAll(): void {
		this.closedHandled = true;
		for (const id of [...this.workers.keys()]) {
			this.stopWorker(id);
		}
	}

	private rpcRequest(worker: LiveWorker, payload: Record<string, unknown>): Promise<unknown> {
		const id = `sb-${worker.nextSeq++}`;
		const packet = `${JSON.stringify({ id, ...payload })}\n`;
		return new Promise((resolve, reject) => {
			worker.pending.set(id, { resolve, reject });
			if (!worker.child.stdin || !worker.child.stdin.writable) {
				worker.pending.delete(id);
				reject(new Error("fork stdin closed"));
				return;
			}
			worker.child.stdin.write(packet, (err) => {
				if (err) {
					worker.pending.delete(id);
					reject(err);
				}
			});
		});
	}

	private async sendToWorker(row: ForkRow, message: string, _isStart: boolean): Promise<void> {
		const worker = this.ensureWorkerStarted(row);
		row.status = "working";
		row.doing = "thinking…";
		row.lastActiveMs = Date.now();
		this.saveBoard();
		const res = (await this.rpcRequest(worker, {
			type: "prompt",
			message,
		})) as { success?: boolean; error?: string } | undefined;
		if (res && res.success === false && res.error) {
			await this.rpcRequest(worker, {
				type: "prompt",
				message,
				streamingBehavior: "followUp",
			}).catch(() => {});
		}
	}

	private pushMessage(row: ForkRow, role: "user" | "assistant" | "system", text: string): void {
		const trimmed = text.trim();
		if (!trimmed) {
			return;
		}
		row.messages.push({ role, text: trimmed, atMs: Date.now() });
		if (row.messages.length > MAX_TRANSCRIPT_MESSAGES) {
			row.messages.splice(0, row.messages.length - MAX_TRANSCRIPT_MESSAGES);
		}
	}

	private handleWorkerLine(forkId: string, worker: LiveWorker, line: string): void {
		let event: Record<string, unknown>;
		try {
			event = JSON.parse(line) as Record<string, unknown>;
		} catch {
			return;
		}
		if (event.type === "response" && typeof event.id === "string") {
			const pending = worker.pending.get(event.id);
			if (pending) {
				worker.pending.delete(event.id);
				if (event.success === false) {
					pending.reject(new Error(String(event.error ?? "RPC command failed")));
				} else {
					pending.resolve(event);
				}
			}
			return;
		}
		const row = resolveForkByQuery(this.state, forkId);
		if (!row) {
			return;
		}
		switch (event.type) {
			case "agent_start":
				row.status = "working";
				row.doing = "working…";
				row.lastActiveMs = Date.now();
				this.emitChange();
				break;
			case "tool_execution_start": {
				const toolName = String(event.toolName ?? "tool");
				const args = (event.args ?? {}) as Record<string, unknown>;
				const bucket = countBucketForTool(toolName);
				row.toolCounts[bucket] = (row.toolCounts[bucket] ?? 0) + 1;
				const cmd = typeof args.command === "string" ? args.command : undefined;
				const file = typeof args.path === "string" ? args.path : undefined;
				const summary = cmd
					? `bash: ${cmd.slice(0, 60)}`
					: file
						? `${toolName}: ${path.basename(file)}`
						: toolName;
				row.doing = summary;
				if (cmd) {
					for (const url of extractPrUrls(cmd)) {
						if (!row.watchUrls.includes(url)) {
							row.watchUrls.push(url);
						}
					}
				}
				row.recentTools.push({ name: toolName, summary, atMs: Date.now() });
				if (row.recentTools.length > MAX_RECENT_TOOLS) {
					row.recentTools.splice(0, row.recentTools.length - MAX_RECENT_TOOLS);
				}
				row.lastActiveMs = Date.now();
				this.emitChange();
				break;
			}
			case "message_end": {
				const msg = event.message as {
					role?: string;
					content?: Array<{ type?: string; text?: string }>;
					usage?: { totalTokens?: number };
				} | undefined;
				if (msg?.usage?.totalTokens) {
					row.tokensUsed += msg.usage.totalTokens;
				}
				if (msg?.role === "assistant" && Array.isArray(msg.content)) {
					const text = msg.content
						.filter((part) => part.type === "text" && typeof part.text === "string")
						.map((part) => part.text ?? "")
						.join("\n")
						.trim();
					if (text) {
						this.pushMessage(row, "assistant", text);
						row.report = firstSentence(text);
						if (this.writingToKey !== row.keyName && Date.now() - this.startedAtMs > 1500) {
							row.unread = true;
						}
					}
				}
				row.lastActiveMs = Date.now();
				this.emitChange();
				break;
			}
			case "agent_settled":
			case "agent_end": {
				this.pollBackgroundSignals();
				if (row.needs === "answer" || row.needs === "unblock") {
					row.status = "needs you";
				} else if (row.watchUrls.length > 0) {
					row.status = "waiting";
				} else {
					row.status = "idle";
				}
				row.doing = undefined;
				row.lastActiveMs = Date.now();
				this.saveBoard();
				this.emitChange();
				break;
			}
		}
	}
}
