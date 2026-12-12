import * as path from "node:path";
import { CustomEditor, type ExtensionAPI, type ExtensionContext, type Theme } from "@earendil-works/pi-coding-agent";
import {
	type AutocompleteItem,
	type AutocompleteProvider,
	type Component,
	matchesKey,
	truncateToWidth,
} from "@earendil-works/pi-tui";
import {
	closedForks,
	completeKeyNames,
	effectiveStatus,
	formatActionCounts,
	type ForkRow,
	topLevelForks,
} from "./board.ts";
import type { ForkSupervisor } from "./forks.ts";

function padRight(text: string, width: number): string {
	const visible = text.length;
	return visible >= width ? text.slice(0, width) : `${text}${" ".repeat(width - visible)}`;
}

function stateBadge(row: ForkRow, theme: Theme): string {
	const status = effectiveStatus(row);
	if (status === "needs you") {
		return theme.fg("warning", "needs you");
	}
	if (status === "stopped mid-turn") {
		return theme.fg("error", "stopped mid-turn");
	}
	if (status === "working") {
		return theme.fg("success", "working");
	}
	if (status === "waiting") {
		const prSuffix =
			row.watchUrls.length > 0
				? ` #${row.watchUrls[0].split("/").pop() ?? ""}`
				: "";
		return theme.fg("accent", `waiting${prSuffix}`);
	}
	return theme.fg("dim", "idle");
}

function renderBoardLines(supervisor: ForkSupervisor, width: number, theme: Theme, showClosed: boolean): string[] {
	const state = supervisor.state;
	const rows = topLevelForks(state, false);
	const closed = closedForks(state);
	const lines: string[] = [];

	const detailed =
		(supervisor.writingToKey
			? rows.find((r) => r.keyName === supervisor.writingToKey)
			: undefined) ??
		rows.find((r) => effectiveStatus(r) === "needs you") ??
		rows.find((r) => effectiveStatus(r) === "stopped mid-turn") ??
		rows[0];

	if (supervisor.writingToKey) {
		lines.push(
			truncateToWidth(
				theme.fg("accent", `writing to ${supervisor.writingToKey}`) +
					theme.fg("dim", " · esc on empty leaves · ctrl+x tab board"),
				width,
			),
		);
	}

	if (detailed) {
		const header =
			theme.bold(detailed.keyName) +
			theme.fg("dim", ` · ${detailed.friendly}`) +
			"  " +
			stateBadge(detailed, theme);
		lines.push(truncateToWidth(header, width));
		const nowLine = detailed.doing ?? detailed.report ?? "—";
		lines.push(
			truncateToWidth(
				`${theme.fg("dim", "now")} ${theme.fg("accent", nowLine)}`,
				width,
			),
		);
		if (detailed.ask) {
			lines.push(
				truncateToWidth(
					`${theme.fg("warning", "ask")} ${detailed.ask}${detailed.recommend ? theme.fg("dim", ` (rec: ${detailed.recommend})`) : ""}`,
					width,
				),
			);
		}
		lines.push(
			truncateToWidth(
				`${theme.fg("dim", "goal")} ${detailed.workingOn ?? "—"}   ${theme.fg("dim", "model")} ${detailed.model} (${detailed.effort})   ${theme.fg("dim", "folder")} ${path.basename(detailed.project)}`,
				width,
			),
		);
		lines.push(theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 90)))));
	}

	if (rows.length === 0) {
		lines.push(
			truncateToWidth(
				theme.bold("fork board") +
					theme.fg("dim", " · no open forks · ask the switchboard to start work · ctrl+x tab board"),
				width,
			),
		);
	} else {
		rows.forEach((row, index) => {
			const num = index < 9 ? `${index + 1}` : "·";
			const marker =
				supervisor.writingToKey === row.keyName
					? theme.fg("warning", "●")
					: row.unread
						? theme.fg("accent", "◉")
						: " ";
			const testTag = row.testNote ? theme.fg("warning", " test") : "";
			const prTags = row.prs
				.slice(0, 3)
				.map((pr) => theme.fg(pr.reviewFailed || (pr.checksFailed ?? 0) > 0 ? "error" : "accent", `#${pr.number}`))
				.join(" ");
			const right = [prTags, stateBadge(row, theme)].filter(Boolean).join("  ");
			const left = `${theme.fg("dim", num)} ${marker} ${padRight(row.keyName, 24)}${testTag}`;
			lines.push(truncateToWidth(`${left}  ${right}`, width));
		});
	}

	if (closed.length > 0) {
		lines.push(theme.fg("dim", `${closed.length} closed${showClosed ? " (r hides)" : " (r shows)"}`));
		if (showClosed) {
			closed.slice(0, 5).forEach((row, idx) => {
				lines.push(truncateToWidth(theme.fg("dim", `  ${idx + 1}. ${row.keyName} · ${row.friendly}`), width));
			});
		}
	}
	return lines;
}

class SwitchboardEditor extends CustomEditor {
	private readonly supervisor: ForkSupervisor;
	private readonly onTabCycle: (backwards: boolean) => void;
	private readonly onEscapeIdle: () => void;

	constructor(
		tui: ConstructorParameters<typeof CustomEditor>[0],
		theme: ConstructorParameters<typeof CustomEditor>[1],
		keybindings: ConstructorParameters<typeof CustomEditor>[2],
		supervisor: ForkSupervisor,
		onTabCycle: (backwards: boolean) => void,
		onEscapeIdle: () => void,
	) {
		super(tui, theme, keybindings);
		this.supervisor = supervisor;
		this.onTabCycle = onTabCycle;
		this.onEscapeIdle = onEscapeIdle;
	}

	override handleInput(data: string): void {
		const text = this.getText();
		if (matchesKey(data, "escape") && text.length === 0 && this.supervisor.writingToKey) {
			this.onEscapeIdle();
			return;
		}
		if (
			(matchesKey(data, "tab") || matchesKey(data, "shift+tab")) &&
			(text.length === 0 || /^ \S*$/.test(text))
		) {
			this.onTabCycle(matchesKey(data, "shift+tab"));
			return;
		}
		super.handleInput(data);
	}
}

export class SwitchboardUI {
	private readonly pi: ExtensionAPI;
	private readonly supervisor: ForkSupervisor;
	private boardVisible = true;
	private showClosed = false;
	private chordPrefixArmed = false;
	private ctx: ExtensionContext | undefined;
	private unsubBoard: (() => void) | undefined;
	private unsubKeys: (() => void) | undefined;
	private onRunSb: ((args: string[]) => Promise<void>) | undefined;

	constructor(
		pi: ExtensionAPI,
		supervisor: ForkSupervisor,
		onRunSb: (args: string[]) => Promise<void>,
	) {
		this.pi = pi;
		this.supervisor = supervisor;
		this.onRunSb = onRunSb;
	}

	attach(ctx: ExtensionContext): void {
		this.ctx = ctx;
		if (!ctx.hasUI) {
			return;
		}
		this.unsubBoard?.();
		this.unsubBoard = this.supervisor.onChange(() => this.refresh());
		this.unsubKeys?.();
		this.unsubKeys = ctx.ui.onTerminalInput((data) => this.handleTerminalInput(data));
		this.installEditor(ctx);
		this.installAutocomplete(ctx);
		this.refresh();
	}

	detach(): void {
		this.unsubBoard?.();
		this.unsubBoard = undefined;
		this.unsubKeys?.();
		this.unsubKeys = undefined;
	}

	toggleBoard(force?: boolean): void {
		this.boardVisible = force ?? !this.boardVisible;
		this.refresh();
	}

	refresh(): void {
		const ctx = this.ctx;
		if (!ctx?.hasUI) {
			return;
		}
		const needsCount = this.supervisor.state.forks.filter(
			(r) => !r.closed && !r.parentId && effectiveStatus(r) === "needs you",
		).length;
		const unreadCount = this.supervisor.state.forks.filter((r) => !r.closed && r.unread).length;
		const statusBits = [this.supervisor.commandStatus];
		if (needsCount > 0) {
			statusBits.push(`${needsCount} need you`);
		}
		if (unreadCount > 0) {
			statusBits.push(`${unreadCount} unread`);
		}
		ctx.ui.setStatus("switchboard", statusBits.join(" · "));

		if (!this.boardVisible) {
			ctx.ui.setWidget("switchboard-board", undefined);
			return;
		}
		const supervisor = this.supervisor;
		const showClosed = this.showClosed;
		ctx.ui.setWidget(
			"switchboard-board",
			(_tui, theme) => ({
				render: (width: number) => renderBoardLines(supervisor, width, theme, showClosed),
				invalidate: () => {},
			}),
			{ placement: "aboveEditor" },
		);
	}

	private installEditor(ctx: ExtensionContext): void {
		ctx.ui.setEditorComponent((tui, editorTheme, keybindings) =>
			new SwitchboardEditor(
				tui,
				editorTheme,
				keybindings,
				this.supervisor,
				(backwards) => this.cyclePromptFork(backwards),
				() => {
					this.supervisor.writingToKey = undefined;
					this.refresh();
				},
			),
		);
	}

	private installAutocomplete(ctx: ExtensionContext): void {
		const supervisor = this.supervisor;
		ctx.ui.addAutocompleteProvider((current: AutocompleteProvider): AutocompleteProvider => ({
			getSuggestions(lines, cursorLine, cursorCol, options) {
				const line = lines[cursorLine] ?? "";
				const prefix = line.slice(0, cursorCol);
				if (prefix.startsWith(" ")) {
					const afterSpace = prefix.slice(1);
					if (afterSpace.startsWith("sb ")) {
						const rest = afterSpace.slice(3);
						const items: AutocompleteItem[] = supervisor.commandTree.map((node) => ({
							value: node.name,
							label: node.name,
							description: node.about,
						}));
						const filtered = items.filter((item) => item.value.startsWith(rest));
						return filtered.length > 0 ? { items: filtered, prefix: rest } : null;
					}
					if (!afterSpace.includes(" ")) {
						const matches = completeKeyNames(afterSpace, supervisor.state.forks);
						if (matches.length > 0) {
							return {
								items: matches.map((key) => ({ value: ` ${key} `, label: key })),
								prefix,
							};
						}
					}
				}
				return current.getSuggestions(lines, cursorLine, cursorCol, options);
			},
			applyCompletion(lines, cursorLine, cursorCol, item, prefix) {
				if (prefix.startsWith(" ") && !prefix.slice(1).startsWith("sb ")) {
					const line = lines[cursorLine] ?? "";
					const nextLine = `${item.value}${line.slice(cursorCol)}`;
					const updated = [...lines];
					updated[cursorLine] = nextLine;
					return { lines: updated, cursorLine, cursorCol: item.value.length };
				}
				return current.applyCompletion(lines, cursorLine, cursorCol, item, prefix);
			},
		}));
	}

	private cyclePromptFork(backwards: boolean): void {
		const ctx = this.ctx;
		if (!ctx?.hasUI) {
			return;
		}
		const open = topLevelForks(this.supervisor.state, false);
		if (open.length === 0) {
			return;
		}
		const current = ctx.ui.getEditorText().trim();
		const idx = open.findIndex((f) => f.keyName === current);
		const nextIdx =
			idx === -1
				? 0
				: (idx + (backwards ? open.length - 1 : 1)) % open.length;
		const chosen = open[nextIdx];
		ctx.ui.setEditorText(` ${chosen.keyName} `);
		this.supervisor.writingToKey = chosen.keyName;
		chosen.unread = false;
		this.refresh();
	}

	private handleTerminalInput(data: string): { consume?: boolean } | undefined {
		if (this.chordPrefixArmed) {
			this.chordPrefixArmed = false;
			if (matchesKey(data, "tab")) {
				this.openBoardOverlay().catch(() => {});
				return { consume: true };
			}
			if (matchesKey(data, "ctrl+x")) {
				const target = this.currentTargetKey();
				if (target) {
					const outcome = this.supervisor.closeFork(target);
					if (outcome.warning) {
						this.ctx?.ui.notify(outcome.warning, "warning");
					}
				}
				return { consume: true };
			}
			if (matchesKey(data, "ctrl+c")) {
				const target = this.currentTargetKey();
				if (target) {
					this.supervisor.interruptFork(target).catch(() => {});
				}
				return { consume: true };
			}
			if (data === "x" || data === "X") {
				this.toggleBoard();
				return { consume: true };
			}
		}
		if (matchesKey(data, "ctrl+x")) {
			this.chordPrefixArmed = true;
			return undefined;
		}
		return undefined;
	}

	currentTargetKey(): string | undefined {
		const rows = topLevelForks(this.supervisor.state, false);
		return (
			this.supervisor.writingToKey ??
			rows.find((r) => effectiveStatus(r) === "needs you")?.keyName ??
			rows[0]?.keyName
		);
	}

	async openBoardOverlay(initialKey?: string): Promise<void> {
		const ctx = this.ctx;
		if (!ctx?.hasUI) {
			return;
		}
		const supervisor = this.supervisor;
		let selectedKey = initialKey ?? this.currentTargetKey();
		let draft = "";
		let showToolDetails = false;

		await ctx.ui.custom<void>(
			(tui, theme, _keybindings, done) => {
				const unsub = supervisor.onChange(() => tui.requestRender());
				const component: Component & { dispose?: () => void } = {
					dispose: () => unsub(),
					invalidate: () => {},
					handleInput: (data: string) => {
						const rows = topLevelForks(supervisor.state, false);
						const closed = closedForks(supervisor.state);
						if (draft.length > 0) {
							if (matchesKey(data, "return")) {
								const target = selectedKey;
								const msg = draft.trim();
								draft = "";
								if (target && msg) {
									if (msg.startsWith("sb ")) {
										this.onRunSb?.(msg.slice(3).trim().split(/\s+/)).catch(() => {});
									} else {
										supervisor.sendUserWords(target, msg).catch(() => {});
									}
								}
								tui.requestRender();
								return;
							}
							if (matchesKey(data, "backspace")) {
								draft = draft.slice(0, -1);
								tui.requestRender();
								return;
							}
							if (matchesKey(data, "escape")) {
								draft = "";
								tui.requestRender();
								return;
							}
							if (data.length === 1 && data >= " ") {
								draft += data;
								tui.requestRender();
								return;
							}
							return;
						}
						if (matchesKey(data, "escape") || data === "x") {
							done();
							return;
						}
						if (data === "r") {
							this.showClosed = !this.showClosed;
							tui.requestRender();
							return;
						}
						if (data === "t") {
							showToolDetails = !showToolDetails;
							tui.requestRender();
							return;
						}
						if (data === "y") {
							const active = rows.find((r) => r.keyName === selectedKey) ?? rows[0];
							if (active?.recommend) {
								supervisor.sendUserWords(active.keyName, active.recommend).catch(() => {});
							}
							return;
						}
						if (data === "c") {
							const active = rows.find((r) => r.keyName === selectedKey) ?? rows[0];
							if (active && effectiveStatus(active) === "stopped mid-turn") {
								supervisor.sendUserWords(active.keyName, "continue").catch(() => {});
							}
							return;
						}
						if (data === "d") {
							const active = rows.find((r) => r.keyName === selectedKey) ?? rows[0];
							if (active && effectiveStatus(active) === "stopped mid-turn") {
								supervisor.dismissMidTurn(active.keyName);
							}
							return;
						}
						if (data >= "1" && data <= "9") {
							const idx = Number(data) - 1;
							if (this.showClosed && closed[idx]) {
								const reopened = supervisor.reopenClosedFork(closed[idx].id);
								selectedKey = reopened.keyName;
								supervisor.writingToKey = reopened.keyName;
							} else if (rows[idx]) {
								selectedKey = rows[idx].keyName;
								supervisor.writingToKey = rows[idx].keyName;
								rows[idx].unread = false;
							}
							tui.requestRender();
							return;
						}
						if (data.length === 1 && data >= " ") {
							draft = data;
							tui.requestRender();
						}
					},
					render: (width: number) => {
						const rows = topLevelForks(supervisor.state, false);
						const current = rows.find((r) => r.keyName === selectedKey) ?? rows[0];
						const lines: string[] = [];
						lines.push(
							truncateToWidth(
								theme.bold("Pi Switchboard") +
									theme.fg("dim", "  1-9 select · y accept · c continue · d dismiss · r closed · t tools · x/esc close"),
								width,
							),
						);
						lines.push(theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 100)))));
						for (const line of renderBoardLines(supervisor, width, theme, this.showClosed)) {
							lines.push(line);
						}
						if (current) {
							lines.push(theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 100)))));
							const page = supervisor.readForkPage(current.id);
							if (page?.title) {
								lines.push(truncateToWidth(theme.bold(`Page: ${page.title}`), width));
								for (const item of page.items ?? []) {
									const mark = item.checked ? "[x]" : "[ ]";
									lines.push(truncateToWidth(`  ${mark} ${item.label}`, width));
								}
							}
							const recentMessages = current.messages.slice(-10);
							for (const msg of recentMessages) {
								const prefix =
									msg.role === "user" ? theme.fg("accent", "You: ") : theme.bold(`${current.keyName}: `);
								lines.push(truncateToWidth(`${prefix}${msg.text.replace(/\s+/g, " ")}`, width));
							}
							const counts = formatActionCounts(current.toolCounts);
							if (counts) {
								lines.push(truncateToWidth(theme.fg("dim", `Actions: ${counts}`), width));
							}
							if (showToolDetails) {
								for (const tool of current.recentTools) {
									lines.push(truncateToWidth(theme.fg("dim", `  • ${tool.summary}`), width));
								}
							}
						}
						lines.push(theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 100)))));
						lines.push(
							truncateToWidth(
								`${theme.fg("accent", `> ${selectedKey ?? "none"}:`)} ${draft || theme.fg("dim", "type message & Enter...")}`,
								width,
							),
						);
						return lines;
					},
				};
				return component;
			},
			{ overlay: true },
		);
		this.refresh();
	}
}
