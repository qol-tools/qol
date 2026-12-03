use anyhow::{bail, Context, Result};
use qol_log::incident::Summary;
use std::ffi::OsString;

const USAGE: &str = "usage: qol incidents [list | show [name] | clear]";

pub(crate) fn run(args: &[OsString]) -> Result<()> {
    let args: Vec<&str> = args.iter().filter_map(|arg| arg.to_str()).collect();
    match args.as_slice() {
        [] | ["list"] => list(),
        ["show"] => show(None),
        ["show", name] => show(Some(name)),
        ["clear"] => clear(),
        _ => bail!("{USAGE}"),
    }
}

fn list() -> Result<()> {
    let incidents = qol_log::incident::list();
    if incidents.is_empty() {
        println!("No incidents in {}", qol_log::incident::dir().display());
        return Ok(());
    }
    let now = now_ms();
    for incident in &incidents {
        println!(
            "{} ago, {} time{}: {}",
            age(now.saturating_sub(incident.last_ms)),
            incident.count,
            if incident.count == 1 { "" } else { "s" },
            incident.what
        );
        println!("    {}", incident.path.display());
    }
    Ok(())
}

fn show(name: Option<&str>) -> Result<()> {
    let incidents = qol_log::incident::list();
    let incident = match name {
        None => incidents.first(),
        Some(name) => find(&incidents, name),
    };
    let Some(incident) = incident else {
        bail!("no incident matches; run qol incidents list");
    };
    let text = std::fs::read_to_string(&incident.path)
        .with_context(|| format!("reading {}", incident.path.display()))?;
    print!("{text}");
    Ok(())
}

fn find<'a>(incidents: &'a [Summary], name: &str) -> Option<&'a Summary> {
    let name = name.to_ascii_lowercase();
    incidents.iter().find(|incident| {
        let stem = incident
            .path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        stem.contains(&name) || incident.signature.to_ascii_lowercase().contains(&name)
    })
}

fn clear() -> Result<()> {
    let incidents = qol_log::incident::list();
    let mut removed = 0;
    for incident in &incidents {
        if std::fs::remove_file(&incident.path).is_ok() {
            removed += 1;
        }
    }
    println!(
        "Removed {removed} incident file{}",
        if removed == 1 { "" } else { "s" }
    );
    Ok(())
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_millis())
        .unwrap_or(0)
}

fn age(ms: u128) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => format!("{} min", seconds / 60),
        3600..=86_399 => format!("{} h", seconds / 3600),
        _ => format!("{} days", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn summary(file: &str, signature: &str) -> Summary {
        Summary {
            path: PathBuf::from(format!("/logs/incidents/{file}.log")),
            signature: signature.into(),
            what: String::new(),
            count: 1,
            last_ms: 0,
        }
    }

    #[test]
    fn show_finds_an_incident_by_file_or_signature() {
        let incidents = [
            summary(
                "qol-shot--screenshot--preview-drawn",
                "qol-shot screenshot preview-drawn",
            ),
            summary(
                "qol-tray--panic--src-main.rs-4",
                "qol-tray panic src/main.rs:4",
            ),
        ];
        let cases = [
            ("preview", Some(0)),
            ("QOL-TRAY", Some(1)),
            ("src/main.rs", Some(1)),
            ("alt-tab", None),
        ];
        for (name, expected) in cases {
            let found = find(&incidents, name).map(|incident| {
                incidents
                    .iter()
                    .position(|candidate| candidate == incident)
                    .unwrap()
            });
            assert_eq!(found, expected, "{name}");
        }
    }

    #[test]
    fn ages_read_in_the_largest_whole_unit() {
        let cases = [
            (0, "0 s"),
            (59_999, "59 s"),
            (60_000, "1 min"),
            (3_600_000, "1 h"),
            (172_800_000, "2 days"),
        ];
        for (ms, expected) in cases {
            assert_eq!(age(ms), expected, "{ms}");
        }
    }
}
