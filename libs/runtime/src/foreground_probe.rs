use std::fmt::{Display, Write};
use std::time::Duration;

use qol_windowing::foreground::{
    AppTarget, End, Event, Handed, Hazard, Lacks, Lead, Observer, Press, Refusal, Request, Rival,
    Target,
};

pub const REQUESTED: &str = "ACTIVATE_REQ";
pub const ENDED: &str = "ACTIVATE_END";

pub struct ForegroundProbe {
    who: &'static str,
    notes: String,
}

pub fn foreground_probe(who: &'static str) -> ForegroundProbe {
    ForegroundProbe {
        who,
        notes: String::new(),
    }
}

impl ForegroundProbe {
    pub fn noting(mut self, name: &str, value: impl Display) -> Self {
        let _ = write!(self.notes, " {name}={value}");
        self
    }
}

impl Observer for ForegroundProbe {
    fn event(&mut self, event: &Event) {
        if let Some((tag, line)) = line(self.who, &self.notes, event) {
            crate::probe::probe(tag, &line);
        }
    }
}

pub fn rival_label(rival: Option<Rival>) -> &'static str {
    match rival {
        Some(Rival::Requester) => "requester",
        Some(Rival::Displaced) => "displaced",
        Some(Rival::Third) => "third",
        Some(Rival::Unknown) => "unknown",
        None => "none",
    }
}

pub fn handed_label(outcome: Handed) -> &'static str {
    match outcome {
        Handed::Front => "front",
        Handed::Stale => "stale",
        Handed::Yielded(_) => "yielded",
        Handed::Outranked => "outranked",
        Handed::Refused(_) => "refused",
    }
}

fn press_label(press: Option<Press>) -> &'static str {
    match press {
        Some(Press::Pointer) => "pointer",
        Some(Press::Key) => "key",
        None => "none",
    }
}

fn target_label(target: &Target) -> String {
    match target {
        Target::Window(id) => format!("window:{}", crate::probe::token(id.as_str())),
        Target::App(AppTarget::Pid(pid)) => format!("pid:{pid}"),
        Target::App(AppTarget::Id(id)) => format!("app:{}", crate::probe::token(id)),
    }
}

fn lead_label(lead: Lead) -> &'static str {
    match lead {
        Lead::Assert => "assert",
        Lead::Follow => "follow",
    }
}

fn hazard_label(hazard: Hazard) -> &'static str {
    match hazard {
        Hazard::None => "none",
        Hazard::RequesterClosing => "requester_closing",
    }
}

fn end_label(end: End) -> &'static str {
    match end {
        End::Settled => "settled",
        End::Unwatched => "unwatched",
        End::Yielded(_) => "yielded",
        End::Superseded => "superseded",
        End::TargetGone => "target_gone",
        End::NeverAppeared => "never_appeared",
        End::Lost(_) => "lost",
        End::Refused(Refusal::Unsupported(Lacks::Platform)) => "refused_no_platform",
        End::Refused(Refusal::Unsupported(Lacks::DisplayServer)) => "refused_no_display_server",
        End::Refused(Refusal::Unsupported(Lacks::AppTarget)) => "refused_no_app_target",
        End::Refused(Refusal::NoSuchTarget) => "refused_no_such_target",
        End::Refused(Refusal::NotTrusted) => "refused_not_trusted",
        End::Refused(Refusal::AssertFailed) => "refused_assert_failed",
    }
}

fn press_of(end: End) -> Option<Press> {
    match end {
        End::Yielded(press) => Some(press),
        End::Settled
        | End::Unwatched
        | End::Superseded
        | End::TargetGone
        | End::NeverAppeared
        | End::Lost(_)
        | End::Refused(_) => None,
    }
}

fn requested(who: &str, notes: &str, ticket: u64, request: &Request, pid: Option<u32>) -> String {
    let pid = pid.map_or_else(|| "none".to_string(), |pid| pid.to_string());
    format!(
        "who={who} ticket={ticket} target={} lead={} hazard={} patience_ms={} pid={pid}{notes}",
        target_label(&request.target),
        lead_label(request.lead),
        hazard_label(request.hazard),
        request.patience.as_millis(),
    )
}

fn ended(
    who: &str,
    ticket: u64,
    at: Duration,
    end: End,
    asserts: u8,
    rival: Option<Rival>,
) -> String {
    format!(
        "who={who} ticket={ticket} elapsed_ms={} end={} asserts={asserts} press={} rival={}",
        at.as_millis(),
        end_label(end),
        press_label(press_of(end)),
        rival_label(rival),
    )
}

fn line(who: &str, notes: &str, event: &Event) -> Option<(&'static str, String)> {
    match event {
        Event::Aimed {
            ticket,
            request,
            pid,
        } => Some((
            REQUESTED,
            requested(who, notes, ticket.number(), request, *pid),
        )),
        Event::Ended {
            ticket,
            end,
            at,
            asserts,
            rival,
        } => Some((
            ENDED,
            ended(who, ticket.number(), *at, *end, *asserts, *rival),
        )),
        Event::Asserted { .. } | Event::Seen { .. } | Event::Handed { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use qol_windowing::WindowId;

    use super::*;

    const PATIENCE: Duration = Duration::from_millis(1050);

    fn request(target: Target, lead: Lead, hazard: Hazard) -> Request {
        Request {
            target,
            lead,
            hazard,
            patience: PATIENCE,
        }
    }

    #[test]
    fn a_request_line_names_who_asked_and_what_for() {
        let cases = [
            (
                Target::Window(WindowId::from_u32(0x2a)),
                Lead::Assert,
                Hazard::RequesterClosing,
                Some(77),
                "",
                "who=alt-tab ticket=3 target=window:0x2a lead=assert hazard=requester_closing \
                 patience_ms=1050 pid=77",
            ),
            (
                Target::App(AppTarget::Id("com.apple.finder".to_string())),
                Lead::Follow,
                Hazard::None,
                None,
                "",
                "who=alt-tab ticket=3 target=app:com.apple.finder lead=follow hazard=none \
                 patience_ms=1050 pid=none",
            ),
            (
                Target::App(AppTarget::Pid(9)),
                Lead::Assert,
                Hazard::None,
                Some(9),
                " secure_input=true",
                "who=alt-tab ticket=3 target=pid:9 lead=assert hazard=none patience_ms=1050 \
                 pid=9 secure_input=true",
            ),
        ];
        for (target, lead, hazard, pid, notes, expected) in cases {
            let request = request(target, lead, hazard);
            assert_eq!(requested("alt-tab", notes, 3, &request, pid), expected);
        }
    }

    #[test]
    fn an_end_line_names_the_outcome_the_press_and_the_rival() {
        let cases = [
            (
                End::Settled,
                1,
                None,
                "end=settled asserts=1 press=none rival=none",
            ),
            (
                End::Yielded(Press::Pointer),
                1,
                Some(Rival::Displaced),
                "end=yielded asserts=1 press=pointer rival=displaced",
            ),
            (
                End::Yielded(Press::Key),
                0,
                Some(Rival::Third),
                "end=yielded asserts=0 press=key rival=third",
            ),
            (
                End::Lost(Rival::Unknown),
                4,
                Some(Rival::Unknown),
                "end=lost asserts=4 press=none rival=unknown",
            ),
            (
                End::Superseded,
                2,
                Some(Rival::Requester),
                "end=superseded asserts=2 press=none rival=requester",
            ),
            (
                End::Refused(Refusal::NotTrusted),
                3,
                Some(Rival::Displaced),
                "end=refused_not_trusted asserts=3 press=none rival=displaced",
            ),
            (
                End::Refused(Refusal::Unsupported(Lacks::DisplayServer)),
                0,
                None,
                "end=refused_no_display_server asserts=0 press=none rival=none",
            ),
        ];
        for (end, asserts, rival, expected) in cases {
            assert_eq!(
                ended("reveal", 8, Duration::from_millis(412), end, asserts, rival),
                format!("who=reveal ticket=8 elapsed_ms=412 {expected}")
            );
        }
    }

    #[test]
    fn ends_of_a_different_kind_never_share_a_label() {
        let ends = [
            End::Settled,
            End::Unwatched,
            End::Yielded(Press::Pointer),
            End::Superseded,
            End::TargetGone,
            End::NeverAppeared,
            End::Lost(Rival::Third),
            End::Refused(Refusal::Unsupported(Lacks::Platform)),
            End::Refused(Refusal::Unsupported(Lacks::DisplayServer)),
            End::Refused(Refusal::Unsupported(Lacks::AppTarget)),
            End::Refused(Refusal::NoSuchTarget),
            End::Refused(Refusal::NotTrusted),
            End::Refused(Refusal::AssertFailed),
        ];
        let labels: std::collections::BTreeSet<&str> =
            ends.iter().map(|end| end_label(*end)).collect();
        assert_eq!(labels.len(), ends.len());
    }

    #[test]
    fn only_the_start_and_the_end_of_a_request_become_shared_lines() {
        let silent = [
            Event::Handed {
                pid: 4,
                outcome: Handed::Front,
            },
            Event::Handed {
                pid: 4,
                outcome: Handed::Outranked,
            },
        ];
        for event in &silent {
            assert_eq!(line("popup", "", event), None);
        }
    }

    #[test]
    fn a_note_is_appended_to_the_request_line_in_the_order_it_was_added() {
        let probe = foreground_probe("alt-tab")
            .noting("secure_input", true)
            .noting("space", 2);
        assert_eq!(probe.notes, " secure_input=true space=2");
    }
}
