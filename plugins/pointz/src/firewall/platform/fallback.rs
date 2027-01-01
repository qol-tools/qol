use qol_headless::DoctorCheckResult;
use qol_runtime::NotHere;

use super::super::{details, ports_label};

const NO_FIREWALL_RULES: NotHere =
    NotHere::new(&[], "PointZ manages firewall rules only on Windows");

pub(crate) fn check(id: &str) -> DoctorCheckResult {
    DoctorCheckResult::warn(
        id,
        format!(
            "PointZ does not inspect the {} firewall; phones need {} open",
            qol_platform::os::current_name(),
            ports_label()
        ),
    )
    .with_details(details("not_inspected"))
}

pub(crate) fn allow(_public: bool) -> Result<String, String> {
    Err(NO_FIREWALL_RULES.into())
}

pub(crate) fn remove() -> Result<String, String> {
    Ok(format!(
        "PointZ adds no {} firewall rule, so it removed nothing",
        qol_platform::os::current_name()
    ))
}

#[cfg(test)]
mod tests {
    use qol_headless::DoctorStatus;

    use super::*;

    #[test]
    fn fallback_platforms_warn_without_inspecting_or_changing_rules() {
        let result = check("firewall");
        assert_eq!(result.status, DoctorStatus::Warn);
        assert!(result.fix.is_none());
        assert_eq!(result.details.unwrap()["rule_changed"], false);
        assert!(allow(false).is_err());
        assert!(allow(true).is_err());
        assert!(remove().is_ok());
    }
}
