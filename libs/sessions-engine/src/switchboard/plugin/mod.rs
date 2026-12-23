use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub(super) const NAME: &str = "qol-switchboard";
pub(super) const BOARD_TOOL: &str = "mcp__qol-switchboard__fork_board";
pub(super) const RESUME_TOOL: &str = "mcp__qol-switchboard__resume_session";
pub(super) const ACCOUNTS_TOOL: &str = "mcp__qol-switchboard__fork_accounts";
pub(super) const CLOSE_TOOL: &str = "mcp__qol-switchboard__fork_close";
pub(super) const BOARD_COMMAND: &str = "/board";
const FOLDER: &str = "plugin";
const MANIFEST: &str = r#"{
  "name": "qol-switchboard",
  "version": "1.23.0",
  "description": "Starts each switchboard fork in its project folder, files each fork's final report on the fork board beside the chat and logs it as a row in the chat without a switchboard turn, files a fork under needs you from what the fork itself states with fork_needs and never from a model's reading of its report, holds a fork's turn open once until it has stated that, keeps the notice that the user resumed a fork out of the switchboard's context, runs each fork's pull request watcher under CLI Sessions, files a merged result without waking its fork, gives each fork any other watcher result, keeps each fork's identity, done mark and stop in one session record, brings each unfinished fork back into the agent list when the switchboard opens, hides each fork's agent list row while the board shows it, and draws the session in view in one layout in every state: its goal and what reads like a page (a fork's workflow page while that fork or one of its sub-forks is the one viewed or written to, its test, its question) at the top, and its status line right over the fork list with what it does, its sub-forks and its tags, the switchboard's with each account's 5-hour and weekly limits, its context and what it spent, sending a failed check's note to its fork as the user's words, hands a problem a fork found outside its task to the fork that owns the topic or to a new fork of the switchboard's own, closes a fork an agent asked to close with fork_close only once the user approves it in a dialog, and lets the switchboard read and set the Claude account new forks start on.",
  "types": "./types/index.d.ts"
}
"#;
const HOOKS: &str = r#"{
  "modules": ["./register.tsx"]
}
"#;
const MODULE: &str = include_str!("register.tsx");
const STATE_TYPES: &str = include_str!("types.d.ts");
const MODULE_TESTS: &str = include_str!("register.test.tsx");
const RETIRED: [&str; 1] = ["hooks/register.ts"];

pub(super) fn dir(switchboard: &Path) -> PathBuf {
    switchboard.join(FOLDER)
}

fn files() -> [(&'static str, &'static str); 5] {
    [
        (".claude-plugin/plugin.json", MANIFEST),
        ("hooks/hooks.json", HOOKS),
        ("hooks/register.tsx", MODULE),
        ("types/index.d.ts", STATE_TYPES),
        ("tests/register.test.tsx", MODULE_TESTS),
    ]
}

pub(super) fn stale(dir: &Path) -> Vec<&'static str> {
    files()
        .into_iter()
        .filter(|(relative, contents)| {
            !fs::read_to_string(dir.join(relative)).is_ok_and(|current| current == *contents)
        })
        .map(|(relative, _)| relative)
        .chain(
            RETIRED
                .into_iter()
                .filter(|relative| dir.join(relative).exists()),
        )
        .collect()
}

pub(super) fn write(dir: &Path) -> Result<()> {
    for (relative, contents) in files() {
        let path = dir.join(relative);
        if fs::read_to_string(&path).is_ok_and(|current| current == contents) {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        qol_fs::atomic_write(&path, contents.as_bytes())
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    for relative in RETIRED {
        let path = dir.join(relative);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("failed to remove {}", path.display()))
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_event_is_hooked_twice_without_a_matcher() {
        let mut seen = std::collections::HashSet::new();
        for line in MODULE.lines() {
            let Some(rest) = line.trim_start().strip_prefix("on('") else {
                continue;
            };
            let Some((event, after)) = rest.split_once('\'') else {
                continue;
            };
            if after.starts_with(", async") || after.starts_with(", (") {
                assert!(seen.insert(event), "on('{event}') is hooked twice without a matcher, which Claude Code refuses to load");
            }
        }
        assert!(seen.contains("session.send"));
    }

    #[test]
    fn the_plugin_lives_in_the_switchboard_folder_and_names_itself() {
        assert_eq!(
            dir(Path::new("/data/sessions/switchboard")),
            Path::new("/data/sessions/switchboard/plugin")
        );
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(manifest["name"], NAME);
        let hooks: serde_json::Value = serde_json::from_str(HOOKS).unwrap();
        assert_eq!(hooks["modules"], serde_json::json!(["./register.tsx"]));
        assert_eq!(manifest["types"], "./types/index.d.ts");
        assert!(MODULE.contains("from '../types'"));
        assert!(STATE_TYPES.contains("board: Shaped<Entry[]>"));
    }

    #[test]
    fn the_module_places_new_project_forks_and_leaves_resumes_alone() {
        for needle in [
            "const FORK = 'project-fork'",
            "on('agent.spawn', { subagentType: FORK }, async ($, e, next) => {",
            "if (e.parentAgentId !== undefined && !mayMessage(list, e.parentAgentId, e.resume.agentId)) return { deny: FORK_TO_FORK }",
            "if (e.agentId !== undefined && CROSS_SESSION.test(e.tool)) return { deny: FORK_RESUME }",
            "const prompt = withLauncher(e.prompt, e.parentAgentId)",
            "(e.parentAgentId === undefined ? handoffClaims.get(e.description) : undefined) ?? (await recordClaim($, e.description, cwd, parent))",
            "if (claimed !== undefined && 'refused' in claimed) return { deny: claimed.refused }",
            "const spawnAs = { ...e, cwd, prompt, ...(model === undefined ? {} : { model }) }",
            "return next({ ...spawnAs, description: claimed.description })",
            "if (key !== undefined) await recordPart($, key, agentId)",
            "on('session.send', async ($, e, next) => {",
            "if (e.agentId !== undefined && !mayMessage(list, e.agentId, e.to)) return { isDelivered: false, reason: FORK_TO_FORK }",
            "next.called ? next(e) : { deny:",
            "const PROJECT = /^\\s*Project:\\s*(.+?)\\s*$/",
        ] {
            assert!(MODULE.contains(needle), "{needle}");
        }
    }

    #[test]
    fn a_message_to_a_fork_brings_back_its_own_conversation_and_never_a_takeover() {
        for needle in [
            "on('tool.call', { tool: SEND }, async ($, e, next) => {",
            "if (!isUndelivered(answer)) return answer",
            "const revived = await revive($, target)",
            "'sessions', 'switchboard', 'adopt', '--conversations', conversations, '--conversation'",
            "...(isFresh ? ['--fresh'] : [])",
            "$.env.get('QOL_SWITCHBOARD_CONVERSATIONS')",
            "const adopted = await adoptFork($, e.to, false)",
            "const merged = await withRecords($, mergeBoards(healed(earlier),",
        ] {
            assert!(MODULE.contains(needle), "{needle}");
        }
        assert!(MODULE.contains(&format!(
            "'{}', '--conversations'",
            super::super::adopt::ADOPT
        )));
        for retired in [
            "take over",
            "takeOver",
            "takeoverPrompt",
            "read the end of it",
        ] {
            assert!(!MODULE.contains(retired), "{retired}");
        }
        for retired in ["take over", "the stopped fork's own description"] {
            assert!(!super::super::role(&[]).contains(retired), "{retired}");
        }
        assert!(MODULE_TESTS.contains("reaches it in its own conversation under a new id"));
    }

    #[test]
    fn the_module_files_fork_reports_on_the_board_and_serves_its_tool_and_command() {
        for needle in [
            "on('session.append', async ($, e, next) => {",
            "(origin !== 'peer' && origin !== 'task-notification')) return next(e)",
            "const HANDBACK = /^(Another Claude session sent a message:\\n<agent-message from=",
            "const NOTIFICATION = /^<task-notification>\\n[\\s\\S]*<\\/task-notification>$/",
            "if (agentId === undefined || !isFork(agentId)) return undefined",
            "Send \"{entry.recommend}\" to {keyName(entry.name)}?",
            "const STATED_KINDS: Record<string, Kind> = { answer: 'ask', test: 'test', unblock: 'blocked', nothing: 'note' }",
            "const NEEDS_NAME = 'mcp__qol-switchboard__fork_needs'",
            "on('tool.call', { tool: NEEDS_NAME }, async ($, e) =>",
            "on('classic.SubagentStop', async ($, e, next) => {",
            "return standingOf(entry) ?? { kind: 'ask', isAssumed: true }",
            "if (!isKilledOnly(e.text)) await openTurn($, forkId, e.turnId, startedByUser(e.text))",
            "!(entry.isAssumed === true && (runsOwnWork(entry, states) || forksUnder(list, entry).some(sub => isBusy(sub, states))))",
            "await answered($, sent.agentId).catch(() => undefined)",
            "const boardLine = (entry: Entry): string => `[fork board] ${keyName(entry.name)}: ${entry.headline}`",
            "headline: headlineOf(report)",
            "on('ui.render', { component: 'Pane', requestId: PANE }",
            "$.ui.view({ agentId: entry.agentId })",
            "const text = entry.recommend ?? ''",
            "const sent = await sendTo($, entry, text)",
            "on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {",
            "<Text bold>",
            "return dropAs(reportLine(quiet))",
            "if (docks) void openBoard($, (await read($, current)) !== '')",
            "const TYPED_TOGGLE = /^\\s*qols\\s+board\\s*$/i",
            "on('turn.start', async ($, e, next) => {",
            "on('prompt.autocomplete', async ($, e, next) => {",
            "on('prompt.edit', async ($, e, next) => {",
            "return dropAs(`→ ${keyOf(at.entry)}`)",
            "const said = withHookContext(fromUser(withHeld(at.message, taken)), hooked.context)",
            "await sayAsUser($, at.entry, said, forget)",
            "const sent = await sendTo($, entry, said, direct($)).catch(() => undefined)",
            "const hooked = await promptHooks($, at.entry, at.message)",
            "return next({ ...e, text: withHeld(text, taken), ...(hooked.context.length === 0 ? {} : { context: [...(e.context ?? []), ...hooked.context] }) })",
            "$.env.get('CLAUDE_CONFIG_DIR')",
            "const own = project === undefined || !(await isTrustedFolder($, project)) ? [] : await Promise.all(",
            "await file($, { agentId, status: 'completed', report: last.answer })",
            "if (last !== undefined && last.turnId !== turnId) return",
            "if (e.agentId !== undefined && !isHeld && !isKilledOnly(e.text)) {",
            "await fillLaunchers($).catch(() => undefined)",
            "await messagesOf($, agentId)",
            "...missingForks(rows, [...records.values()], await $.clock.now())",
            "<Text dimColor>{'writing to  '}</Text>",
            "on('prompt.change', async ($, e, next) => {",
            "const typed = e.props.origin.kind === 'composer' ? undefined : typedByUser(e.props.text)",
            "const owners = recordOwners([...records.values()])",
        ] {
            assert!(MODULE.contains(needle), "{needle}");
        }
        assert!(MODULE.contains(&format!("const TOOL_NAME = '{BOARD_TOOL}'")));
        let tool = BOARD_TOOL.strip_prefix(&format!("mcp__{NAME}__")).unwrap();
        assert!(MODULE.contains(&format!("const TOOL = '{tool}'")));
        let command = BOARD_COMMAND.strip_prefix('/').unwrap();
        assert!(MODULE.contains(&format!("const PANE = '{command}'")));
        assert!(MODULE_TESTS.contains(BOARD_TOOL));
        assert!(MODULE.contains(&format!("const RESUME_NAME = '{RESUME_TOOL}'")));
        let resume = RESUME_TOOL.strip_prefix(&format!("mcp__{NAME}__")).unwrap();
        assert!(MODULE.contains(&format!("const RESUME = '{resume}'")));
        assert!(MODULE.contains("'adopt', '--conversations', conversations"));
        assert!(MODULE_TESTS.contains(RESUME_TOOL));
        assert!(MODULE.contains(&format!("const ACCOUNTS_NAME = '{ACCOUNTS_TOOL}'")));
        let accounts = ACCOUNTS_TOOL
            .strip_prefix(&format!("mcp__{NAME}__"))
            .unwrap();
        assert!(MODULE.contains(&format!("const ACCOUNTS = '{accounts}'")));
        assert!(MODULE_TESTS.contains(ACCOUNTS_TOOL));
        assert!(MODULE.contains(&format!("const CLOSE_TOOL_NAME = '{CLOSE_TOOL}'")));
        let close = CLOSE_TOOL.strip_prefix(&format!("mcp__{NAME}__")).unwrap();
        assert!(MODULE.contains(&format!("const CLOSE_TOOL = '{close}'")));
        assert!(MODULE.contains("on('tool.call', { tool: CLOSE_TOOL_NAME }, async ($, e) => {"));
        assert!(MODULE.contains("{ options: [CLOSE_NO, CLOSE_YES], header: CLOSE_HEADER }"));
        assert!(MODULE_TESTS.contains(CLOSE_TOOL));
        for needle in [
            "const HANDOFF_NAME = 'mcp__qol-switchboard__fork_handoff'",
            "on('tool.call', { tool: HANDOFF_NAME }, async ($, e) => {",
            "if (caller.launcher !== undefined) return { deny: HANDOFF_TOP_ONLY }",
            "if (!wasShownEarlier(agentId)) {",
            "if (e.agentId !== undefined) stepsStarted.set(e.agentId, { turnId: e.turnId, index: e.index })",
            "const claimed = await recordClaim($, `${key}: ${words}`, project).catch(() => undefined)",
            "const started = await $.agent.spawn(handoffSpawn(keyOf(caller), description, project, problem))",
            "for (const handoff of handoffsWaiting.splice(0)) await startHandoff($, handoff)",
        ] {
            assert!(MODULE.contains(needle), "{needle}");
        }
        assert!(MODULE_TESTS.contains("mcp__qol-switchboard__fork_handoff"));
        for retired in [
            "Recommend(?:ed)?",
            "<kind>: <headline>",
            "const HEADER",
            "fork_done",
            "isDoneOpen",
            "HAIKU",
            "parseSorting",
        ] {
            assert!(!MODULE.contains(retired), "{retired}");
        }
        let version_question =
            "$.model.complete({ model: word, prompt: 'Reply with ok.', maxTokens: 1 })";
        assert!(MODULE.contains(version_question));
        assert_eq!(MODULE.matches("$.model.").count(), 1);
        for name in [
            "a fork that asked the user still needs you after turns the user did not start end without the ask",
            "a turn that ends with nothing stated needs you for a fork the switchboard started and never for a sub-fork",
            "cannot end a turn before it stated what it needs",
            "no model sorts a report",
        ] {
            assert!(MODULE_TESTS.contains(name), "{name}");
        }
    }

    #[test]
    fn the_module_runs_fork_watchers_under_cli_sessions_and_answers_a_reopened_forks_turn_itself() {
        for needle in [
            "on('tool.call', { tool: 'Bash' }, async ($, e, next) => {",
            "e.run_in_background !== true",
            "'fork-watch', '--agent', agentId, '--conversation', conversation",
            "$.process.run([program, 'fork-watch', '--deliver']",
            "$.env.get('QOL_CLI_SESSIONS')",
            "$.env.get('QOL_SWITCHBOARD_WATCHES')",
            "$.env.get('QOL_SWITCHBOARD_KNOCKS')",
            "const taken = await recordRun($, 'mail', [])",
            "$.clock.every(DELIVER_MS, () => void deliverMail($))",
            "return next(MESSAGING.test(e.tool) ? asFork(e) : e)",
            "$.env.get('QOL_SWITCHBOARD_STATE_LOOKS')",
            "$.env.get('QOL_SWITCHBOARD_MARKS')",
            "$.env.get('QOL_SWITCHBOARD_MODELS')",
            "$.env.get('QOL_SWITCHBOARD_CHORDS')",
            "[program, 'sessions', 'switchboard', 'hook', 'release-chords', launch]",
            "[program, 'sessions', 'switchboard', 'hook', 'admit-model', id]",
            "if (e.reason !== 'clear' && e.reason !== 'resume') await releaseChords($).catch(() => undefined)",
            "[program, 'sessions', 'switchboard', 'hook', 'fork-states']",
            "if (result.exit_code === MERGED_EXIT && (await fileMerged($, result, fork).then(() => true, () => false))) return true",
            "'open · CLI Sessions watching' : 'open · no watcher'",
            "const cutIfWorking = ({ isRunOver, ...entry }: Entry): Entry => ({ ...entry, isWorking: false, ...(entry.isWorking && isRunOver !== true ? { isInterrupted: true } : {}) })",
            "mergeBoards(healed(earlier), live.length === 0 ? healed(own).map(cutIfWorking) : own.map(withoutStoredNotice))",
            "const sent = await sendTo($, entry, CONTINUE)",
            "!entry.isDismissed && entry.successor === undefined && entry.isDone !== true",
            "[program, 'sessions', noun, verb, ...args]",
            "await recordRun($, 'resume', ['--key', marked])",
            "'--description', claimed?.description ?? session.description",
            "await recordRun($, 'done', ['--key', row.key, '--reason', CLOSED_REASON])",
            "const recent = recentlyClosed(everyRow)",
            "void recordRun($, 'archive', ['--key', entry.key])",
            "void recordRun($, 'stopped', ['--key', before.key])",
            "const merged = await withRecords($, mergeBoards(healed(earlier), live.length === 0 ? healed(own).map(cutIfWorking) : own.map(withoutStoredNotice)))",
            "const sent = await sendTo($, entry, REOPENED, holdingVia($, direct($), RESTARTED_REPLY, isCut(entry)))",
            "await (isCut(entry) ? sendTo($, entry, CONTINUE, viaBand($, true)) : sendTo($, entry, BACK, holdingVia($, viaBand($, true), RESTARTED_REPLY)))",
            "backAtRestart(placed.filter(row => merged.some(one => one.agentId === row.agentId)))",
            "const reply = await heldReply($, e.agentId, e.turnId)",
            "if (hold.turnId === undefined && isFresh && text.includes(hold.text)) {",
            "if (e.index === 0) {",
            ".then(() => reopenForks($))",
            "if (isReady) await ready($)",
            "sendTo($, await placed($, agentId, name, project), message, viaBand($))",
            "await drainOutbox($).catch(() => undefined)",
            "next.origin.plugin === NAME",
            "loading ??= loadSaved($).catch(() => {",
            "on('ui.render', { component: 'Placed' }, async ($, e, next) => {",
            "await $.ui.place({ id })",
        ] {
            assert!(MODULE.contains(needle), "{needle}");
        }
        for retired in [
            "QOL_SWITCHBOARD_WAKE",
            "wakeForks",
            "clock.after(WAKE",
            "heard",
        ] {
            assert!(!MODULE.contains(retired), "{retired}");
        }
        assert!(STATE_TYPES.contains("pulls: Pull[]"));
        assert!(MODULE_TESTS.contains("runs under CLI Sessions, and no other command is rewritten"));
        assert!(MODULE_TESTS.contains("the plugin answers its turn so no model runs"));
    }

    #[test]
    fn writing_creates_every_file_replaces_a_stale_one_and_keeps_the_rest() {
        let root = tempfile::tempdir().unwrap();
        let plugin = dir(root.path());
        fs::create_dir_all(plugin.join("hooks")).unwrap();
        fs::write(plugin.join("hooks/register.ts"), "retired").unwrap();
        fs::write(plugin.join("hooks/register.tsx"), "stale").unwrap();
        let types = plugin.join(".claude-plugin/types/claude-code/index.d.ts");
        fs::create_dir_all(types.parent().unwrap()).unwrap();
        fs::write(&types, "laid by Claude Code").unwrap();
        write(&plugin).unwrap();
        for (relative, contents) in files() {
            assert_eq!(
                fs::read_to_string(plugin.join(relative)).unwrap(),
                contents,
                "{relative}"
            );
        }
        assert_eq!(fs::read_to_string(&types).unwrap(), "laid by Claude Code");
        assert!(!plugin.join("hooks/register.ts").exists());
        let written = fs::metadata(plugin.join("hooks/register.tsx"))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        write(&plugin).unwrap();
        let again = fs::metadata(plugin.join("hooks/register.tsx"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(written, again, "an unchanged file is not rewritten");
    }

    #[test]
    fn the_module_draws_the_pages_the_page_verb_keeps_and_stamps_a_forks_page_call() {
        for needle in [
            format!("$.env.get('{}')", super::super::PAGES_ENV),
            "$.clock.every(DELIVER_MS, () => void refreshPages($))".to_owned(),
            "const ran = await verbExec($, 'page', 'read', [])".to_owned(),
            "await verbExec($, 'page', 'clear', ['--owner', owner])".to_owned(),
            "const ran = await verbExec($, 'page', 'answer', ['--id', live.page.id, '--item', item, '--verdict', verdict".to_owned(),
            "await sayAsUser($, owner, said, onLost)".to_owned(),
            "await verbExec($, 'page', 'clear', ['--owner', row.key])".to_owned(),
            "const MESSAGING = /__session_(send|inbox|board|page)$/".to_owned(),
        ] {
            assert!(MODULE.contains(&needle), "{needle}");
        }
        assert!(STATE_TYPES.contains("pages: LivePage[]"));
        assert!(
            MODULE_TESTS.contains("the fork in view's page sits over the rule and the fork list")
        );
    }

    #[test]
    fn the_module_names_open_pull_requests_by_the_sessions_cli_sessions_links_them_to() {
        assert!(MODULE.contains(&format!("$.env.get('{}')", super::super::PRS_ENV)));
        assert!(STATE_TYPES.contains("session?: string"));
    }
}
