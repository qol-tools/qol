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
	childForks,
	closedForks,
	completeKeyNames,
	effectiveStatus,
	formatActionCounts,
	formatAge,
	formatForkRowLine,
	formatPrBadge,
	formatStateBadge,
	formatStatusDot,
	formatTokens,
	type ForkPr,
	type ForkRow,
	MAX_INLINE_FORK_ROWS,
	OVERLAY_LIST_WINDOW,
	renderInlineBoardLines,
	topLevelForks,
} from "./board.ts";
import type { ForkSupervisor } from "./forks.ts";

function formatPrDetailLine(pr: ForkPr, theme: Theme): string {
	const parts: string[] = [formatPrBadge(pr, theme)];
	if (pr.state === "merged") {
		parts.push(theme.fg("dim", pr.mergeCommit ? `merged ${pr.mergeCommit.slice(0, 7)}` : "merged"));
	} else if (pr.state === "closed") {
		parts.push(theme.fg("dim", "closed, not merged"));
	} else if (pr.merging) {
		parts.push(theme.fg("accent", "merging"));
	} else if (pr.autoMerge) {
		parts.push(theme.fg("accent", "auto-merge"));
	} else {
		parts.push("open");
	}
	if (pr.checksTotal !== undefined && pr.checksTotal > 0) {
		if ((pr.checksFailed ?? 0) > 0) {
			parts.push(theme.fg("error", `${pr.checksFailed} failed`));
		} else {
			parts.push(theme.fg("dim", `${pr.checksPassed ?? 0}/${pr.checksTotal} checks`));
		}
	}
	if (pr.reviewFailed) {
		parts.push(theme.fg("error", "review failed"));
	}
	if (pr.liveTestNeeded) {
		parts.push(theme.fg("warning", "live test needed"));
	}
	if (pr.helpedBy) {
		parts.push(theme.fg("dim", `helped by ${pr.helpedBy}`));
	}
	if (pr.state === "open") {
		parts.push(pr.watched === false ? theme.fg("error", "unwatched") : theme.fg("dim", "watched"));
	}
	return parts.join(" · ");
}

function renderOverlayDetails(
	supervisor: ForkSupervisor,
	current: ForkRow,
	width: number,
	theme: Theme,
	showClosedSubforks: boolean,
	showToolDetails: boolean,
): string[] {
	const state = supervisor.state;
	const lines: string[] = [];
	const header =
		theme.bold(current.keyName) +
		theme.fg("dim", ` · ${current.friendly}`) +
		"  " +
		formatStateBadge(current, state, theme);
	lines.push(truncateToWidth(header, width));

	for (const pr of current.prs.slice(0, 4)) {
		lines.push(truncateToWidth(`  ${formatPrDetailLine(pr, theme)}`, width));
	}

	const nowLine = current.doing ?? current.report ?? "—";
	lines.push(truncateToWidth(`${theme.fg("dim", "now")} ${theme.fg("accent", nowLine)}`, width));

	if (current.ask) {
		const rec = current.recommend ? theme.fg("dim", ` (rec: ${current.recommend} · press y)`) : "";
		lines.push(truncateToWidth(`${theme.fg("warning", "ask")} ${current.ask}${rec}`, width));
	}

	lines.push(truncateToWidth(`${theme.fg("dim", "goal")} ${current.workingOn ?? "—"}`, width));
	if (current.doneWhen) {
		lines.push(truncateToWidth(`${theme.fg("dim", "done when")} ${current.doneWhen}`, width));
	}

	const age = formatAge(Date.now() - current.lastActiveMs);
	const tokens = formatTokens(current.tokensUsed);
	lines.push(
		truncateToWidth(
			`${theme.fg("dim", "model")} ${current.model} (${current.effort})   ` +
				`${theme.fg("dim", "folder")} ${path.basename(current.project)}   ` +
				`${theme.fg("dim", "used")} ${tokens} · ${age}`,
			width,
		),
	);

	const allSubs = childForks(state, current.id, true);
	if (allSubs.length > 0) {
		const openSubs = allSubs.filter((s) => !s.closed);
		const closedSubs = allSubs.filter((s) => s.closed);
		const shownSubs = showClosedSubforks ? allSubs : openSubs;
		const subSummary =
			shownSubs.map((s) => s.subforkWord ?? s.keyName).join(", ") || "none";
		const closedBit =
			closedSubs.length > 0
				? theme.fg("dim", ` (${closedSubs.length} closed · i ${showClosedSubforks ? "hides" : "shows"})`)
				: "";
		lines.push(truncateToWidth(`${theme.fg("dim", "sub-forks")} ${subSummary}${closedBit}`, width));
	}

	const page = supervisor.readForkPage(current.id);
	if (page?.title) {
		lines.push(truncateToWidth(theme.bold(`Page: ${page.title}`), width));
		for (const item of page.items ?? []) {
			const mark = item.checked ? "[x]" : "[ ]";
			lines.push(truncateToWidth(`  ${mark} ${item.label}`, width));
		}
	}

	const recentMessages = current.messages.slice(-8);
	if (recentMessages.length > 0) {
		lines.push(theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 100)))));
		for (const msg of recentMessages) {
			const prefix =
				msg.role === "user" ? theme.fg("accent", "you: ") : theme.bold(`${current.keyName}: `);
			lines.push(truncateToWidth(`${prefix}${msg.text.replace(/\s+/g, " ")}`, width));
		}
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
	private boardVisible = false;
	private showClosed = false;
	private overlayOpen = false;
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
		const openRows = topLevelForks(this.supervisor.state, false);
		const closedCount = closedForks(this.supervisor.state).length;
		const needsCount = openRows.filter((r) => effectiveStatus(r) === "needs you").length;
		const workingCount = openRows.filter((r) => effectiveStatus(r) === "working").length;
		const unreadCount = this.supervisor.state.forks.filter((r) => !r.closed && r.unread).length;

		const statusBits = [this.supervisor.commandStatus];
		if (this.supervisor.writingToKey) {
			statusBits.push(`writing to ${this.supervisor.writingToKey}`);
		}
		if (needsCount > 0) {
			statusBits.push(`${needsCount} need you`);
		}
		if (workingCount > 0) {
			statusBits.push(`${workingCount} working`);
		}
		if (openRows.length > 0 && needsCount === 0 && workingCount === 0) {
			statusBits.push(`${openRows.length} ${openRows.length === 1 ? "fork" : "forks"}`);
		}
		if (unreadCount > 0) {
			statusBits.push(`${unreadCount} unread`);
		}
		if (openRows.length === 0 && closedCount > 0) {
			statusBits.push(`${closedCount} closed`);
		}
		statusBits.push("/board");
		ctx.ui.setStatus("switchboard", statusBits.join(" · "));

		if (!this.boardVisible || openRows.length === 0) {
			ctx.ui.setWidget("switchboard-board", undefined);
			return;
		}

		const supervisor = this.supervisor;
		ctx.ui.setWidget(
			"switchboard-board",
			(_tui, theme) => ({
				render: (width: number) =>
					renderInlineBoardLines(
						supervisor.state,
						supervisor.writingToKey,
						width,
						theme,
						MAX_INLINE_FORK_ROWS,
						truncateToWidth,
					),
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
					this.supervisor.saveBoard();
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
		if (chosen.unread) {
			chosen.unread = false;
		}
		this.supervisor.saveBoard();
		this.refresh();
	}

	private handleTerminalInput(data: string): { consume?: boolean } | undefined {
		if (this.chordPrefixArmed) {
			this.chordPrefixArmed = false;
			if (matchesKey(data, "tab")) {
				if (!this.overlayOpen) {
					this.openBoardOverlay().catch(() => {});
				}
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
			if (!this.overlayOpen && data >= "1" && data <= "9") {
				const rows = topLevelForks(this.supervisor.state, false);
				const chosen = rows[Number(data) - 1];
				if (chosen) {
					this.supervisor.writingToKey = chosen.keyName;
					if (chosen.unread) {
						chosen.unread = false;
					}
					this.supervisor.saveBoard();
					this.refresh();
				}
				return { consume: true };
			}
		}
		if (matchesKey(data, "ctrl+x")) {
			this.chordPrefixArmed = true;
			return { consume: true };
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
		if (!ctx?.hasUI || this.overlayOpen) {
			return;
		}
		this.overlayOpen = true;
		const supervisor = this.supervisor;
		let selectedKey = initialKey ?? this.currentTargetKey();
		let scrollOffset = 0;
		let draft = "";
		let showToolDetails = false;
		let showClosedSubforks = false;

		const syncScroll = (rows: ForkRow[]): number => {
			if (rows.length === 0) {
				scrollOffset = 0;
				return -1;
			}
			let idx = rows.findIndex((r) => r.keyName === selectedKey);
			if (idx === -1) {
				idx = 0;
				selectedKey = rows[0].keyName;
			}
			if (idx < scrollOffset) {
				scrollOffset = idx;
			} else if (idx >= scrollOffset + OVERLAY_LIST_WINDOW) {
				scrollOffset = idx - OVERLAY_LIST_WINDOW + 1;
			}
			scrollOffset = Math.max(0, Math.min(scrollOffset, Math.max(0, rows.length - OVERLAY_LIST_WINDOW)));
			return idx;
		};

		try {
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
							if (matchesKey(data, "up") && rows.length > 0) {
								const idx = syncScroll(rows);
								const next = Math.max(0, idx - 1);
								selectedKey = rows[next].keyName;
								supervisor.writingToKey = selectedKey;
								if (rows[next].unread) {
									rows[next].unread = false;
									supervisor.saveBoard();
								}
								syncScroll(rows);
								tui.requestRender();
								return;
							}
							if (matchesKey(data, "down") && rows.length > 0) {
								const idx = syncScroll(rows);
								const next = Math.min(rows.length - 1, idx + 1);
								selectedKey = rows[next].keyName;
								supervisor.writingToKey = selectedKey;
								if (rows[next].unread) {
									rows[next].unread = false;
									supervisor.saveBoard();
								}
								syncScroll(rows);
								tui.requestRender();
								return;
							}
							if (data === "r") {
								this.showClosed = !this.showClosed;
								tui.requestRender();
								return;
							}
							if (data === "i") {
								showClosedSubforks = !showClosedSubforks;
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
									if (rows[idx].unread) {
										rows[idx].unread = false;
										supervisor.saveBoard();
									}
									syncScroll(rows);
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
							const closed = closedForks(supervisor.state);
							const selectedIdx = syncScroll(rows);
							const current = selectedIdx >= 0 ? rows[selectedIdx] : undefined;
							const rule = theme.fg("dim", "─".repeat(Math.max(10, Math.min(width, 100))));
							const lines: string[] = [];

							lines.push(
								truncateToWidth(
									theme.bold("fork board") +
										theme.fg(
											"dim",
											"  ↑/↓ 1-9 select · y accept · c continue · d dismiss · r closed · t tools · x/esc close",
										),
									width,
								),
							);
							lines.push(rule);

							if (current) {
								lines.push(
									...renderOverlayDetails(
										supervisor,
										current,
										width,
										theme,
										showClosedSubforks,
										showToolDetails,
									),
								);
								lines.push(rule);
							}

							if (rows.length === 0) {
								lines.push(
									truncateToWidth(
										theme.fg("dim", "No open forks · ask the switchboard to start work."),
										width,
									),
								);
							} else {
								if (scrollOffset > 0) {
									lines.push(theme.fg("dim", `  ↑ ${scrollOffset} above`));
								}
								const slice = rows.slice(scrollOffset, scrollOffset + OVERLAY_LIST_WINDOW);
								slice.forEach((row, offset) => {
									const absIdx = scrollOffset + offset;
									lines.push(
										formatForkRowLine(
											row,
											absIdx,
											supervisor.state,
											selectedKey,
											width,
											theme,
											truncateToWidth,
										),
									);
									const liveSubs = childForks(supervisor.state, row.id, false).filter((sub) => {
										const st = effectiveStatus(sub);
										return st === "working" || st === "waiting" || st === "needs you";
									});
									for (const sub of liveSubs) {
										const subDot = formatStatusDot(sub, false, theme);
										const subBadge = formatStateBadge(sub, supervisor.state, theme);
										lines.push(
											truncateToWidth(
												`   ${theme.fg("dim", "└")} ${subDot} ${sub.subforkWord ?? sub.keyName}  ${subBadge}`,
												width,
											),
										);
									}
								});
								const below = rows.length - (scrollOffset + slice.length);
								if (below > 0) {
									lines.push(theme.fg("dim", `  ↓ ${below} below`));
								}
							}

							if (closed.length > 0) {
								lines.push(
									theme.fg(
										"dim",
										`${closed.length} closed${this.showClosed ? " (r hides · 1-5 reopens)" : " (r shows)"}`,
									),
								);
								if (this.showClosed) {
									closed.slice(0, 5).forEach((row, idx) => {
										lines.push(
											truncateToWidth(
												theme.fg("dim", `  ${idx + 1}. ${row.keyName} · ${row.friendly}`),
												width,
											),
										);
									});
								}
							}

							lines.push(rule);
							lines.push(
								truncateToWidth(
									`${theme.fg("accent", `> ${selectedKey ?? "none"}:`)} ${
										draft || theme.fg("dim", "type message & Enter...")
									}`,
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
		} finally {
			this.overlayOpen = false;
			this.refresh();
		}
	}
}
