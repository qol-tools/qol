use std::path::PathBuf;

pub(super) const SYNC_DISPLAY: &str = "__GL_SYNC_DISPLAY_DEVICE";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Output {
    pub(super) name: String,
    pub(super) refresh_hz: u32,
    pub(super) primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Compositor {
    pub(super) name: String,
    pub(super) pid: u32,
    pub(super) nvidia_gl: bool,
    pub(super) sync_to_vblank: bool,
    pub(super) sync_display: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SessionFile {
    pub(super) path: PathBuf,
    pub(super) sync_display: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Probe {
    pub(super) compositor: Option<Compositor>,
    pub(super) outputs: Vec<Output>,
    pub(super) session_file: Option<SessionFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    NotApplicable(&'static str),
    Healthy(String),
    Capped(Finding),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Remedy {
    Relogin { file: PathBuf, value: String },
    Export { file: Option<PathBuf>, line: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Finding {
    pub(super) compositor: String,
    pub(super) pid: u32,
    pub(super) fastest: Output,
    pub(super) slowest: Output,
    pub(super) synced_to: Option<String>,
    pub(super) remedy: Remedy,
}

pub(super) fn classify(probe: &Probe) -> Verdict {
    let Some(compositor) = probe.compositor.as_ref() else {
        return Verdict::NotApplicable("no X11 compositor runs in this session");
    };
    if !compositor.nvidia_gl {
        return Verdict::NotApplicable("the compositor does not draw through the NVIDIA GL driver");
    }
    if !compositor.sync_to_vblank {
        return Verdict::Healthy(format!(
            "{} runs with __GL_SYNC_TO_VBLANK=0, so no display paces its frames",
            compositor.name
        ));
    }
    let rated: Vec<&Output> = probe
        .outputs
        .iter()
        .filter(|output| output.refresh_hz > 0)
        .collect();
    let (Some(fastest), Some(slowest)) = (
        fastest_output(&rated),
        rated.iter().copied().min_by_key(|output| output.refresh_hz),
    ) else {
        return Verdict::NotApplicable("no display reports a refresh rate");
    };
    if fastest.refresh_hz == slowest.refresh_hz {
        return Verdict::Healthy(format!(
            "every display runs at {} Hz, so the compositor's sync display does not matter",
            fastest.refresh_hz
        ));
    }
    if let Some(name) = compositor.sync_display.as_deref() {
        match rated.iter().find(|output| output.name == name) {
            Some(output) if output.refresh_hz == fastest.refresh_hz => {
                return Verdict::Healthy(format!(
                    "{} syncs its frames to {name} at {} Hz, the fastest display",
                    compositor.name, output.refresh_hz
                ));
            }
            Some(_) => {}
            None => {
                return Verdict::Healthy(format!(
                    "{} syncs its frames to {SYNC_DISPLAY}={name}, which names no RandR output; qol leaves that choice alone",
                    compositor.name
                ));
            }
        }
    }
    Verdict::Capped(Finding {
        compositor: compositor.name.clone(),
        pid: compositor.pid,
        fastest: fastest.clone(),
        slowest: slowest.clone(),
        synced_to: compositor.sync_display.clone(),
        remedy: remedy(probe, &rated, fastest),
    })
}

fn fastest_output<'a>(rated: &[&'a Output]) -> Option<&'a Output> {
    let top = rated.iter().map(|output| output.refresh_hz).max()?;
    let fastest = || {
        rated
            .iter()
            .copied()
            .filter(move |output| output.refresh_hz == top)
    };
    fastest()
        .find(|output| output.primary)
        .or_else(|| fastest().next())
}

fn remedy(probe: &Probe, rated: &[&Output], fastest: &Output) -> Remedy {
    let line = format!("export {SYNC_DISPLAY}={}", fastest.name);
    let Some(file) = probe.session_file.as_ref() else {
        return Remedy::Export { file: None, line };
    };
    let pending = file.sync_display.as_deref().filter(|value| {
        rated
            .iter()
            .any(|output| output.name == *value && output.refresh_hz == fastest.refresh_hz)
    });
    match pending {
        Some(value) => Remedy::Relogin {
            file: file.path.clone(),
            value: value.to_string(),
        },
        None => Remedy::Export {
            file: Some(file.path.clone()),
            line,
        },
    }
}

impl Finding {
    pub(super) fn display_name(&self) -> String {
        let mut chars = self.compositor.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }

    pub(super) fn summary(&self) -> String {
        let choice = match self.synced_to.as_deref() {
            Some(name) => format!("{SYNC_DISPLAY} is {name}"),
            None => format!("{SYNC_DISPLAY} is not set, so the driver picks one"),
        };
        format!(
            "{} draws every window through the NVIDIA GL driver, which paces it by one display's vblank; {choice}. Windows can then run at {} Hz ({}) instead of {} Hz ({})",
            self.display_name(),
            self.slowest.refresh_hz,
            self.slowest.name,
            self.fastest.refresh_hz,
            self.fastest.name
        )
    }

    pub(super) fn remedy_text(&self) -> String {
        match &self.remedy {
            Remedy::Relogin { file, value } => format!(
                "{} already sets {SYNC_DISPLAY}={value}; log out and back in so {} starts with it",
                file.display(),
                self.display_name()
            ),
            Remedy::Export {
                file: Some(file),
                line,
            } => format!(
                "add `{line}` to {} (replacing any other {SYNC_DISPLAY} line), then log out and back in",
                file.display()
            ),
            Remedy::Export { file: None, line } => format!(
                "set `{line}` in the environment your desktop session starts with, then log out and back in"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, refresh_hz: u32, primary: bool) -> Output {
        Output {
            name: name.into(),
            refresh_hz,
            primary,
        }
    }

    fn mixed() -> Vec<Output> {
        vec![
            output("HDMI-0", 60, false),
            output("DP-2", 165, true),
            output("DP-0", 165, false),
        ]
    }

    fn compositor(nvidia_gl: bool, sync_to_vblank: bool, sync_display: Option<&str>) -> Compositor {
        Compositor {
            name: "cinnamon".into(),
            pid: 1785,
            nvidia_gl,
            sync_to_vblank,
            sync_display: sync_display.map(str::to_string),
        }
    }

    fn session(sync_display: Option<&str>) -> Option<SessionFile> {
        Some(SessionFile {
            path: PathBuf::from("/home/u/.xsessionrc"),
            sync_display: sync_display.map(str::to_string),
        })
    }

    fn probe(
        compositor: Option<Compositor>,
        outputs: Vec<Output>,
        session_file: Option<SessionFile>,
    ) -> Probe {
        Probe {
            compositor,
            outputs,
            session_file,
        }
    }

    fn capped(synced_to: Option<&str>, remedy: Remedy) -> Verdict {
        Verdict::Capped(Finding {
            compositor: "cinnamon".into(),
            pid: 1785,
            fastest: output("DP-2", 165, true),
            slowest: output("HDMI-0", 60, false),
            synced_to: synced_to.map(str::to_string),
            remedy,
        })
    }

    fn export_to_dp2() -> Remedy {
        Remedy::Export {
            file: Some(PathBuf::from("/home/u/.xsessionrc")),
            line: "export __GL_SYNC_DISPLAY_DEVICE=DP-2".into(),
        }
    }

    #[test]
    fn classify_names_the_display_that_paces_the_compositor() {
        let cases = vec![
            (
                "no compositor",
                probe(None, mixed(), session(None)),
                Verdict::NotApplicable("no X11 compositor runs in this session"),
            ),
            (
                "mesa compositor",
                probe(Some(compositor(false, true, None)), mixed(), session(None)),
                Verdict::NotApplicable("the compositor does not draw through the NVIDIA GL driver"),
            ),
            (
                "no rated display",
                probe(
                    Some(compositor(true, true, None)),
                    vec![output("DP-2", 0, true)],
                    session(None),
                ),
                Verdict::NotApplicable("no display reports a refresh rate"),
            ),
            (
                "unset with mixed rates",
                probe(Some(compositor(true, true, None)), mixed(), session(None)),
                capped(None, export_to_dp2()),
            ),
            (
                "set to the slow display",
                probe(
                    Some(compositor(true, true, Some("HDMI-0"))),
                    mixed(),
                    session(None),
                ),
                capped(Some("HDMI-0"), export_to_dp2()),
            ),
            (
                "session file already fixed, compositor not restarted",
                probe(
                    Some(compositor(true, true, None)),
                    mixed(),
                    session(Some("DP-0")),
                ),
                capped(
                    None,
                    Remedy::Relogin {
                        file: PathBuf::from("/home/u/.xsessionrc"),
                        value: "DP-0".into(),
                    },
                ),
            ),
            (
                "session file names the slow display",
                probe(
                    Some(compositor(true, true, None)),
                    mixed(),
                    session(Some("HDMI-0")),
                ),
                capped(None, export_to_dp2()),
            ),
            (
                "no session file known",
                probe(Some(compositor(true, true, None)), mixed(), None),
                capped(
                    None,
                    Remedy::Export {
                        file: None,
                        line: "export __GL_SYNC_DISPLAY_DEVICE=DP-2".into(),
                    },
                ),
            ),
        ];
        for (name, probe, expected) in cases {
            assert_eq!(classify(&probe), expected, "{name}");
        }
    }

    #[test]
    fn classify_stays_quiet_when_no_slow_display_can_pace_the_compositor() {
        let cases = vec![
            (
                "synced to a fast display",
                probe(Some(compositor(true, true, Some("DP-0"))), mixed(), None),
            ),
            (
                "vblank sync off",
                probe(Some(compositor(true, false, None)), mixed(), None),
            ),
            (
                "one rate everywhere",
                probe(
                    Some(compositor(true, true, None)),
                    vec![output("DP-2", 165, true), output("DP-0", 165, false)],
                    None,
                ),
            ),
            (
                "a device name that is not a RandR output",
                probe(Some(compositor(true, true, Some("DFP-3"))), mixed(), None),
            ),
        ];
        for (name, probe) in cases {
            assert!(
                matches!(classify(&probe), Verdict::Healthy(_)),
                "{name}: {:?}",
                classify(&probe)
            );
        }
    }

    #[test]
    fn the_fastest_display_prefers_the_primary_among_ties() {
        let outputs = [
            output("DP-0", 165, false),
            output("HDMI-0", 60, false),
            output("DP-2", 165, true),
        ];
        let rated: Vec<&Output> = outputs.iter().collect();
        assert_eq!(
            fastest_output(&rated).map(|o| o.name.as_str()),
            Some("DP-2")
        );
        let no_primary = [output("DP-0", 165, false), output("DP-2", 165, false)];
        let rated: Vec<&Output> = no_primary.iter().collect();
        assert_eq!(
            fastest_output(&rated).map(|o| o.name.as_str()),
            Some("DP-0")
        );
    }

    #[test]
    fn the_report_names_both_rates_and_the_exact_line() {
        let Verdict::Capped(finding) = capped(None, export_to_dp2()) else {
            unreachable!()
        };
        let summary = finding.summary();
        assert!(
            summary.starts_with("Cinnamon draws every window"),
            "{summary}"
        );
        assert!(summary.contains("60 Hz (HDMI-0)"), "{summary}");
        assert!(summary.contains("165 Hz (DP-2)"), "{summary}");
        assert!(summary.contains("is not set"), "{summary}");
        assert_eq!(
            finding.remedy_text(),
            "add `export __GL_SYNC_DISPLAY_DEVICE=DP-2` to /home/u/.xsessionrc (replacing any other __GL_SYNC_DISPLAY_DEVICE line), then log out and back in"
        );
    }
}
