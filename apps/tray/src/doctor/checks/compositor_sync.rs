use super::super::framework::{
    CheckCategory, CheckMeta, CheckReport, DoctorCheck, DoctorContext, PlatformScope,
};
use crate::features::compositor_sync::{diagnosis, Diagnosis};

const ID: &str = "compositor_sync";

pub(super) struct CompositorSyncCheck;

impl DoctorCheck for CompositorSyncCheck {
    fn meta(&self) -> CheckMeta {
        CheckMeta::new(ID, "Compositor frame sync", CheckCategory::HostSurface)
            .platform(PlatformScope::Linux)
    }

    fn run(&self, _ctx: &DoctorContext) -> CheckReport {
        report(diagnosis())
    }
}

fn report(diagnosis: Diagnosis) -> CheckReport {
    let Some(remedy) = diagnosis.remedy else {
        return CheckReport::ok(diagnosis.summary);
    };
    let mut report = CheckReport::warn(diagnosis.summary, ID, Vec::new());
    report.advice.push(remedy);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remedy_turns_the_check_into_a_warning_with_advice() {
        let healthy = report(Diagnosis {
            summary: "fine".into(),
            remedy: None,
        });
        assert!(healthy.issues.is_empty());
        assert!(healthy.advice.is_empty());
        let capped = report(Diagnosis {
            summary: "capped".into(),
            remedy: Some("log out and back in".into()),
        });
        assert_eq!(capped.issues.len(), 1);
        assert_eq!(capped.advice, vec!["log out and back in".to_string()]);
    }
}
