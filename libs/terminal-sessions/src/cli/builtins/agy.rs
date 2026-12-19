use crate::cli::{
    CliLaunchProgram, CliSessionDescriptor, CliSessionEvidence, CliSessionStrategy, CliTool,
};
use crate::SessionFacts;

use super::{agy_tool, fallback_name, AGY_TOOL_ID};

pub(super) struct AgyStrategy {
    tool: CliTool,
}

impl Default for AgyStrategy {
    fn default() -> Self {
        Self { tool: agy_tool() }
    }
}

impl CliSessionStrategy for AgyStrategy {
    fn tool(&self) -> &CliTool {
        &self.tool
    }

    fn priority(&self) -> i32 {
        90
    }

    fn matches(&self, session: &SessionFacts) -> bool {
        session
            .foreground_basenames
            .iter()
            .any(|process| matches!(process.as_str(), "agy" | "antigravity"))
            || session
                .spawn_identity
                .as_ref()
                .is_some_and(|identity| identity.tool.as_str() == AGY_TOOL_ID)
    }

    fn describe(&self, session: &SessionFacts) -> CliSessionDescriptor {
        CliSessionDescriptor {
            tool: self.tool.clone(),
            display_name: fallback_name(session),
            external_id: None,
            external_id_authoritative: false,
            has_activity: None,
            evidence: CliSessionEvidence::default(),
        }
    }

    fn launch(&self) -> Option<CliLaunchProgram> {
        Some(CliLaunchProgram::new(AGY_TOOL_ID))
    }

    fn resume_args(&self, external_id: &str) -> Option<Vec<String>> {
        Some(vec!["--conversation".to_owned(), external_id.to_owned()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackendId, SessionCapabilities, SessionId, SpawnIdentity, SpawnKey, SpawnSurface};

    fn facts(processes: &[&str], tool: Option<&str>) -> SessionFacts {
        SessionFacts {
            id: SessionId::new(BackendId::new("kitty").unwrap(), "1").unwrap(),
            root_pid: 42,
            cwd: "/work/qol".to_owned(),
            title: "agy".to_owned(),
            at_prompt: false,
            focused: true,
            reported_cmd: None,
            foreground_basenames: processes.iter().map(|s| (*s).to_owned()).collect(),
            foreground_pids: Vec::new(),
            capabilities: SessionCapabilities::ALL,
            spawn_identity: tool.map(|id| SpawnIdentity {
                key: SpawnKey::new("switchboard").unwrap(),
                tool: crate::cli::CliToolId::new(id).unwrap(),
                surface: SpawnSurface::Tab,
            }),
        }
    }

    #[test]
    fn matches_agy_process_or_spawn_identity_and_provides_launch_and_resume() {
        let strategy = AgyStrategy::default();
        assert!(strategy.matches(&facts(&["agy"], None)));
        assert!(strategy.matches(&facts(&["antigravity"], None)));
        assert!(strategy.matches(&facts(&["node"], Some("agy"))));
        assert!(!strategy.matches(&facts(&["claude"], Some("claude"))));
        assert_eq!(strategy.launch(), Some(CliLaunchProgram::new("agy")));
        assert_eq!(
            strategy.resume_args("conv-123"),
            Some(vec!["--conversation".to_owned(), "conv-123".to_owned()])
        );
    }
}
