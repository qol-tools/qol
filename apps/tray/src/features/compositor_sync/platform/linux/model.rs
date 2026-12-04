use super::login_config::FILE as LOGIN_FILE;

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
pub(super) enum Flipping {
    Allowed,
    Off,
    Unreadable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Probe {
    pub(super) compositor: Option<Compositor>,
    pub(super) outputs: Vec<Output>,
    pub(super) flipping: Flipping,
    pub(super) returns_at_login: bool,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            compositor: None,
            outputs: Vec::new(),
            flipping: Flipping::Unreadable("not read".into()),
            returns_at_login: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    NotApplicable(&'static str),
    Healthy(String),
    Capped(Finding),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    Flipping,
    FlippingAtLogin,
    FlippingUnreadable(String),
    SlowSyncDisplay(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Finding {
    pub(super) compositor: String,
    pub(super) pid: u32,
    pub(super) fastest: Output,
    pub(super) slowest: Output,
    pub(super) cause: Cause,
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
            "every display runs at {} Hz, so no slower display can hold the compositor back",
            fastest.refresh_hz
        ));
    }
    let capped = |cause| {
        Verdict::Capped(Finding {
            compositor: compositor.name.clone(),
            pid: compositor.pid,
            fastest: fastest.clone(),
            slowest: slowest.clone(),
            cause,
        })
    };
    match &probe.flipping {
        Flipping::Allowed => return capped(Cause::Flipping),
        Flipping::Unreadable(why) => return capped(Cause::FlippingUnreadable(why.clone())),
        Flipping::Off => {}
    }
    let slow_sync = compositor.sync_display.as_deref().filter(|name| {
        rated
            .iter()
            .any(|output| output.name == *name && output.refresh_hz < fastest.refresh_hz)
    });
    if let Some(name) = slow_sync {
        return capped(Cause::SlowSyncDisplay(name.to_string()));
    }
    if probe.returns_at_login {
        return capped(Cause::FlippingAtLogin);
    }
    Verdict::Healthy(format!(
        "NVIDIA flipping is off, so the {} Hz display no longer holds {} to its rate",
        slowest.refresh_hz, compositor.name
    ))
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

impl Finding {
    pub(super) fn display_name(&self) -> String {
        let mut chars = self.compositor.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }

    pub(super) fn qol_can_repair(&self) -> bool {
        matches!(self.cause, Cause::Flipping | Cause::FlippingAtLogin)
    }

    pub(super) fn title(&self) -> String {
        format!(
            "{} can hold windows to {} Hz",
            self.display_name(),
            self.slowest.refresh_hz
        )
    }

    pub(super) fn notice(&self) -> String {
        let remedy = self.remedy_text();
        let mut chars = remedy.chars();
        let remedy: String = chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
        format!("{}.\n\n{remedy}.", self.summary())
    }

    pub(super) fn summary(&self) -> String {
        let why = match &self.cause {
            Cause::Flipping => "NVIDIA page flipping is on, and a flip across displays waits for the slowest one".to_string(),
            Cause::FlippingAtLogin => format!(
                "NVIDIA page flipping is off now, but ~/{LOGIN_FILE} turns it back on at the next login, and a flip across displays waits for the slowest one"
            ),
            Cause::FlippingUnreadable(why) => format!(
                "qol could not read whether NVIDIA page flipping is on ({why}), and a flip across displays waits for the slowest one"
            ),
            Cause::SlowSyncDisplay(name) => format!("{SYNC_DISPLAY}={name} paces it by that display"),
        };
        format!(
            "{} draws every window through the NVIDIA GL driver; {why}. Windows then run at {} Hz ({}) instead of {} Hz ({})",
            self.display_name(),
            self.slowest.refresh_hz,
            self.slowest.name,
            self.fastest.refresh_hz,
            self.fastest.name
        )
    }

    pub(super) fn remedy_text(&self) -> String {
        match &self.cause {
            Cause::Flipping => "run `nvidia-settings -a AllowFlipping=0`, or clear Allow Flipping under OpenGL Settings in NVIDIA X Server Settings".to_string(),
            Cause::FlippingAtLogin => format!(
                "set AllowFlipping to 0 in ~/{LOGIN_FILE}, or clear Allow Flipping under OpenGL Settings in NVIDIA X Server Settings and quit it so it saves"
            ),
            Cause::FlippingUnreadable(_) => "install nvidia-settings so qol can turn flipping off, or clear Allow Flipping under OpenGL Settings in NVIDIA X Server Settings".to_string(),
            Cause::SlowSyncDisplay(name) => format!(
                "remove {SYNC_DISPLAY}={name} from your session environment, or set it to {}, then log out and back in",
                self.fastest.name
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

    fn probe(compositor: Option<Compositor>, outputs: Vec<Output>, flipping: Flipping) -> Probe {
        Probe {
            compositor,
            outputs,
            flipping,
            returns_at_login: false,
        }
    }

    fn stored(mut probe: Probe) -> Probe {
        probe.returns_at_login = true;
        probe
    }

    fn capped(cause: Cause) -> Verdict {
        Verdict::Capped(Finding {
            compositor: "cinnamon".into(),
            pid: 1785,
            fastest: output("DP-2", 165, true),
            slowest: output("HDMI-0", 60, false),
            cause,
        })
    }

    #[test]
    fn classify_names_what_holds_the_compositor_to_the_slow_display() {
        let cases = vec![
            (
                "no compositor",
                probe(None, mixed(), Flipping::Allowed),
                Verdict::NotApplicable("no X11 compositor runs in this session"),
            ),
            (
                "mesa compositor",
                probe(
                    Some(compositor(false, true, None)),
                    mixed(),
                    Flipping::Allowed,
                ),
                Verdict::NotApplicable("the compositor does not draw through the NVIDIA GL driver"),
            ),
            (
                "no rated display",
                probe(
                    Some(compositor(true, true, None)),
                    vec![output("DP-2", 0, true)],
                    Flipping::Allowed,
                ),
                Verdict::NotApplicable("no display reports a refresh rate"),
            ),
            (
                "flipping on, even with the sync display on the fast one",
                probe(
                    Some(compositor(true, true, Some("DP-2"))),
                    mixed(),
                    Flipping::Allowed,
                ),
                capped(Cause::Flipping),
            ),
            (
                "flipping unreadable",
                probe(
                    Some(compositor(true, true, None)),
                    mixed(),
                    Flipping::Unreadable("nvidia-settings could not run".into()),
                ),
                capped(Cause::FlippingUnreadable(
                    "nvidia-settings could not run".into(),
                )),
            ),
            (
                "flipping off, synced to the slow display",
                probe(
                    Some(compositor(true, true, Some("HDMI-0"))),
                    mixed(),
                    Flipping::Off,
                ),
                capped(Cause::SlowSyncDisplay("HDMI-0".into())),
            ),
            (
                "flipping off now, stored on for the next login",
                stored(probe(
                    Some(compositor(true, true, Some("DP-2"))),
                    mixed(),
                    Flipping::Off,
                )),
                capped(Cause::FlippingAtLogin),
            ),
            (
                "flipping on now and stored on",
                stored(probe(
                    Some(compositor(true, true, None)),
                    mixed(),
                    Flipping::Allowed,
                )),
                capped(Cause::Flipping),
            ),
        ];
        for (name, probe, expected) in cases {
            assert_eq!(classify(&probe), expected, "{name}");
        }
    }

    #[test]
    fn classify_stays_quiet_when_no_slow_display_can_hold_the_compositor() {
        let cases = vec![
            (
                "flipping off, sync display unset",
                probe(Some(compositor(true, true, None)), mixed(), Flipping::Off),
            ),
            (
                "flipping off, synced to a fast display",
                probe(
                    Some(compositor(true, true, Some("DP-0"))),
                    mixed(),
                    Flipping::Off,
                ),
            ),
            (
                "flipping off, a device name that is not a RandR output",
                probe(
                    Some(compositor(true, true, Some("DFP-3"))),
                    mixed(),
                    Flipping::Off,
                ),
            ),
            (
                "vblank sync off",
                probe(
                    Some(compositor(true, false, None)),
                    mixed(),
                    Flipping::Allowed,
                ),
            ),
            (
                "one rate everywhere",
                probe(
                    Some(compositor(true, true, None)),
                    vec![output("DP-2", 165, true), output("DP-0", 165, false)],
                    Flipping::Allowed,
                ),
            ),
            (
                "one rate everywhere, stored on for the next login",
                stored(probe(
                    Some(compositor(true, true, None)),
                    vec![output("DP-2", 165, true), output("DP-0", 165, false)],
                    Flipping::Off,
                )),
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
    fn the_report_names_both_rates_and_what_holds_them() {
        let Verdict::Capped(finding) = capped(Cause::Flipping) else {
            unreachable!()
        };
        let summary = finding.summary();
        assert!(
            summary.starts_with("Cinnamon draws every window"),
            "{summary}"
        );
        assert!(summary.contains("page flipping is on"), "{summary}");
        assert!(summary.contains("60 Hz (HDMI-0)"), "{summary}");
        assert!(summary.contains("165 Hz (DP-2)"), "{summary}");
        assert!(finding.qol_can_repair());
        assert!(finding.remedy_text().contains("AllowFlipping=0"));
        let Verdict::Capped(slow) = capped(Cause::SlowSyncDisplay("HDMI-0".into())) else {
            unreachable!()
        };
        assert!(!slow.qol_can_repair());
        let Verdict::Capped(at_login) = capped(Cause::FlippingAtLogin) else {
            unreachable!()
        };
        assert!(at_login.qol_can_repair());
        assert!(
            at_login
                .summary()
                .contains("~/.nvidia-settings-rc turns it back on at the next login"),
            "{}",
            at_login.summary()
        );
        assert_eq!(
            slow.remedy_text(),
            "remove __GL_SYNC_DISPLAY_DEVICE=HDMI-0 from your session environment, or set it to DP-2, then log out and back in"
        );
    }

    #[test]
    fn the_notice_leads_with_the_cap_and_ends_with_the_remedy() {
        let Verdict::Capped(finding) = capped(Cause::Flipping) else {
            unreachable!()
        };
        assert_eq!(finding.title(), "Cinnamon can hold windows to 60 Hz");
        let notice = finding.notice();
        assert!(
            notice.starts_with("Cinnamon draws every window"),
            "{notice}"
        );
        assert!(
            notice.ends_with(
                "Run `nvidia-settings -a AllowFlipping=0`, or clear Allow Flipping under OpenGL Settings in NVIDIA X Server Settings."
            ),
            "{notice}"
        );
    }
}
