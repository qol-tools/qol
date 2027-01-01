mod activity;
mod builtins;
mod chat;
mod chords;
mod composer;
mod evidence;
mod guard;
mod interpreter;
pub mod launch_flags;
mod model;
mod screen;
mod subscription;
pub(crate) mod tail;

use std::sync::Arc;

use crate::SessionFacts;

pub(crate) use builtins::calling_client;
pub use builtins::{
    claude_tool, codex_tool, generic_tool, kimi_tool, pi_tool, search_transcripts,
    session_file_containing_marker, session_file_for_external_id, CLAUDE_TOOL_ACCENT,
    CLAUDE_TOOL_ID, CODEX_TOOL_ACCENT, CODEX_TOOL_ID, GENERIC_TOOL_ACCENT, GENERIC_TOOL_ID,
    KIMI_TOOL_ACCENT, KIMI_TOOL_ID, PI_TOOL_ACCENT, PI_TOOL_ID,
};
pub use chat::{ChatRole, ChatTurn, COMPACTED_SUMMARY_HEADER};
pub use chords::{
    CliChordBinder, CliChordBinding, CliChordFileError, CliChordRelease, CliTakenChord,
};
pub use composer::is_rule;
pub use evidence::{
    CliActivityEvidence, CliComposer, CliDraftStash, CliLaunchProgram, CliModelCatalog,
    CliRemoteControlToggle, CliRuntimeState, CliScreenEvidence, CliSessionEvidence,
    CliViewportState,
};
pub use guard::{read_composer, ComposerGuard, Hold, Typed, Typing, QUIET};
pub use interpreter::{CliInterpreterError, CliSessionInterpreter};
pub use model::{CliSessionDescriptor, CliTool, CliToolColor, CliToolId};
pub use screen::{
    activity_signature, below_composer, composer_busy, composer_draft, composer_screen,
    editor_draft, provider_error_line, without_faint_text,
};
pub use subscription::{CliSessionSubscription, CliSessionSubscriptionError};

pub type CliSessionChangeHandler = Arc<dyn Fn() + Send + Sync + 'static>;

pub const RESERVED_PROMPT_PREFIX: &str = "[qol ";
const HARNESS_BLOCK_PREFIX: char = '<';

pub fn is_typed_prompt(prompt: &str) -> bool {
    !prompt.starts_with(RESERVED_PROMPT_PREFIX) && !prompt.starts_with(HARNESS_BLOCK_PREFIX)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliResumeSettings {
    pub permission_mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub claude_config_dir: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliConversation {
    pub tool: CliToolId,
    pub external_id: String,
    pub cwd: String,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    pub last_active: u64,
    pub pr_urls: Vec<String>,
    pub settings: CliResumeSettings,
    pub transcript: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliConversationMatch {
    pub external_id: String,
    pub excerpt: String,
}

pub trait CliSessionStrategy: Send + Sync {
    fn tool(&self) -> &CliTool;

    fn priority(&self) -> i32 {
        0
    }

    fn matches(&self, session: &SessionFacts) -> bool;

    fn calling_client(&self) -> Option<i32> {
        None
    }

    fn describe(&self, session: &SessionFacts) -> CliSessionDescriptor;

    fn transcript_completion(&self, _session: &SessionFacts, _marker: &str) -> Option<bool> {
        None
    }

    fn transcript_completion_at(
        &self,
        _paths: &[std::path::PathBuf],
        _marker: &str,
    ) -> Option<bool> {
        None
    }

    fn transcript_supported(&self) -> bool {
        false
    }

    fn transcript_paths(&self, _session: &SessionFacts) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    fn chat_transcript(&self, _session: &SessionFacts) -> Option<Vec<ChatTurn>> {
        None
    }

    fn conversation_transcript(&self, _session: &SessionFacts) -> Option<std::path::PathBuf> {
        None
    }

    fn current_model(&self, _session: &SessionFacts) -> Option<String> {
        None
    }

    fn marked_report(&self, _paths: &[std::path::PathBuf], _marker: &str) -> Option<String> {
        None
    }

    fn transcript_report(
        &self,
        _paths: &[std::path::PathBuf],
        _since: std::time::SystemTime,
        _marker: &str,
    ) -> Option<String> {
        None
    }

    fn transcript_fault(
        &self,
        _paths: &[std::path::PathBuf],
        _since: std::time::SystemTime,
        _marker: &str,
    ) -> Option<String> {
        None
    }

    fn transcript_runtime(
        &self,
        _paths: &[std::path::PathBuf],
        _marker: &str,
    ) -> Option<CliRuntimeState> {
        None
    }

    fn interrupt_key(&self) -> &'static str {
        "esc"
    }

    fn subscribe(
        &self,
        _session: &SessionFacts,
        _on_change: CliSessionChangeHandler,
    ) -> Result<Option<CliSessionSubscription>, CliSessionSubscriptionError> {
        Ok(None)
    }

    fn subscription_dir(&self, _session: &SessionFacts) -> Option<std::path::PathBuf> {
        None
    }

    fn classify_screen(&self, _session: &SessionFacts, _screen: &str) -> CliScreenEvidence {
        CliScreenEvidence::default()
    }

    fn ui_rendered(&self, _screen: &str) -> bool {
        false
    }

    fn launch(&self) -> Option<CliLaunchProgram> {
        None
    }

    fn launch_blocker(
        &self,
        _cwd: &std::path::Path,
        _config_dir: Option<&std::path::Path>,
    ) -> Option<String> {
        None
    }

    fn model_catalog(&self) -> Option<CliModelCatalog> {
        None
    }

    fn resume_args(&self, _external_id: &str) -> Option<Vec<String>> {
        None
    }

    fn chord_binder(&self) -> Option<&dyn CliChordBinder> {
        None
    }

    fn resume_settings(&self, _session: &SessionFacts) -> CliResumeSettings {
        CliResumeSettings::default()
    }

    fn closed_conversations(
        &self,
        _homes: &[qol_agent_homes::AgentHome],
        _since: std::time::SystemTime,
    ) -> Vec<CliConversation> {
        Vec::new()
    }

    fn search_conversations(
        &self,
        _homes: &[qol_agent_homes::AgentHome],
        _since: std::time::SystemTime,
        _external_ids: &std::collections::HashSet<String>,
        _terms: &[String],
    ) -> Vec<CliConversationMatch> {
        Vec::new()
    }

    fn keep_open_reason(&self, _session: &SessionFacts) -> Option<String> {
        None
    }

    fn remote_control_url(&self, _session: &SessionFacts) -> Option<String> {
        None
    }

    fn remote_control_toggle(&self) -> Option<CliRemoteControlToggle> {
        None
    }

    fn harness_busy(&self, _session: &SessionFacts) -> bool {
        false
    }

    fn draft_stash(&self) -> Option<CliDraftStash> {
        None
    }

    fn composer(&self, _screen: &str) -> Option<CliComposer> {
        None
    }
}
