use std::path::PathBuf;
use std::sync::Arc;

use crate::capture_path::{
    DisplayChanges, Frames, PathError, PickTrace, Picker, Portal, Provider, Refusal, Report,
    Session, Share, ShareEnded, Shims,
};

const UNSUPPORTED: &str = "qol-performance reads and provides screen frames on Linux only";

fn unsupported() -> PathError {
    PathError::Unsupported(UNSUPPORTED.into())
}

pub(crate) fn report() -> Report {
    Report {
        provider: Provider::Host,
        frames: Frames::Unknown(UNSUPPORTED.into()),
    }
}

pub(crate) fn claim(_shims: &dyn Shims) -> Result<(), PathError> {
    Err(unsupported())
}

pub(crate) fn release(_shims: &dyn Shims) -> Result<(), PathError> {
    Err(unsupported())
}

pub(crate) fn refusal() -> Option<Refusal> {
    Some(Refusal::Unsupported(UNSUPPORTED.into()))
}

pub(crate) fn serve(
    _picker: Arc<dyn Picker>,
    _changes: Box<dyn DisplayChanges>,
    _ended: ShareEnded,
) -> Result<Portal, PathError> {
    Err(unsupported())
}

pub(crate) fn stream(
    _share: &Share,
    _trace: Option<PickTrace>,
    _on_node: &mut dyn FnMut(u32),
) -> Result<(), PathError> {
    Err(unsupported())
}

pub(crate) fn support() -> Result<&'static str, String> {
    Err(format!(
        "{} is not supported: {UNSUPPORTED}",
        qol_platform::os::current_label()
    ))
}

pub(crate) fn session() -> Session {
    Session::Unknown
}

pub(crate) fn frontend_version() -> Result<String, String> {
    Err(UNSUPPORTED.into())
}

pub(crate) fn other_backends() -> Result<Vec<String>, String> {
    Err(UNSUPPORTED.into())
}

pub(crate) fn leftovers() -> Result<Vec<PathBuf>, String> {
    Err(UNSUPPORTED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_names_why_it_is_unknown() {
        assert_eq!(
            report(),
            Report {
                provider: Provider::Host,
                frames: Frames::Unknown(UNSUPPORTED.into()),
            }
        );
        assert_eq!(session(), Session::Unknown);
        assert!(support().is_err_and(|reason| reason.contains(UNSUPPORTED)));
        assert_eq!(frontend_version(), Err(UNSUPPORTED.to_string()));
        assert_eq!(other_backends(), Err(UNSUPPORTED.to_string()));
        assert_eq!(leftovers(), Err(UNSUPPORTED.to_string()));
        assert_eq!(refusal(), Some(Refusal::Unsupported(UNSUPPORTED.into())));
    }

    #[test]
    fn every_action_refuses_with_the_reason() {
        let share = Share {
            source: crate::capture_path::Source::Monitor("DP-1".into()),
            cursor: crate::capture_path::Cursor::Hidden,
        };
        let mut nodes = Vec::new();
        assert_eq!(
            stream(&share, None, &mut |node| nodes.push(node)),
            Err(unsupported())
        );
        assert!(nodes.is_empty());
        assert_eq!(claim(&crate::start::AppShims), Err(unsupported()));
        assert_eq!(release(&crate::start::AppShims), Err(unsupported()));
    }
}
