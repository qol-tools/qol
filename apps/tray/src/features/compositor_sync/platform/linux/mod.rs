mod heal;
mod model;
mod probe;
mod report;

use super::super::Diagnosis;
use model::{classify, Verdict};

pub(crate) fn diagnosis() -> Diagnosis {
    match classify(&probe::probe()) {
        Verdict::NotApplicable(reason) => Diagnosis {
            summary: reason.to_string(),
            remedy: None,
        },
        Verdict::Healthy(summary) => Diagnosis {
            summary,
            remedy: None,
        },
        Verdict::Capped(finding) => Diagnosis {
            summary: finding.summary(),
            remedy: Some(finding.remedy_text()),
        },
    }
}

pub(crate) fn spawn_startup_report() {
    std::thread::spawn(|| {
        if let Some(finding) = heal::run_at_startup(probe::probe()) {
            report::report_once(&finding);
        }
    });
}
