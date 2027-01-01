use chrono::NaiveDateTime;
use qol_config::pages::{Row, Tone};

use super::words::{heading, join, took};
use super::Sheet;
use crate::session::{Act, Session};
use crate::updates::{Run, RunBy};
use qol_config::text::{format_duration, plural};
use qol_runtime::no;

const SHOWN: usize = 8;

pub(super) fn who(run: &Run) -> String {
    match &run.by {
        RunBy::Automatic => "on its own".to_string(),
        RunBy::Qol => "you".to_string(),
        RunBy::Person(name) => name.clone(),
    }
}

pub(super) fn names(run: &Run) -> String {
    if run.upgraded == 0 {
        return format!("{} added", plural(run.added, "package", "packages"));
    }
    let names: Vec<String> = run.groups.iter().map(|(name, _)| name.clone()).collect();
    join(&names)
}

pub(super) fn pages(session: &Session, now: NaiveDateTime) -> Vec<Sheet> {
    let mut sheets = vec![page(session, now)];
    for (index, run) in session.host.runs.iter().take(SHOWN).enumerate() {
        sheets.push(one(index, run, now));
        sheets.extend(packages(index, run));
    }
    sheets
}

fn page(session: &Session, now: NaiveDateTime) -> Sheet {
    let mut sheet = Sheet::new("last", "history");
    sheet.group("history", "what installed lately, newest first.");
    if session.host.runs.is_empty() {
        sheet.row(Row::new("none", no("installs")).value("nothing in the log"));
    }
    for (index, run) in session.host.runs.iter().take(SHOWN).enumerate() {
        let id = format!("run:{index}");
        let row = Row::new(id.clone(), heading(run.start, now))
            .tag(who(run))
            .detail(names(run))
            .open(id);
        sheet.row(match run.bluetooth {
            Some(_) => row.value("Bluetooth restarted").tone(Tone::Attention),
            None => row,
        });
    }
    if let Some(log) = session.host.log.as_ref() {
        sheet.press(
            Row::new("log", "Log").button("open"),
            Act::Open(log.clone()),
        );
    }
    sheet
}

fn one(index: usize, run: &Run, now: NaiveDateTime) -> Sheet {
    let mut sheet = Sheet::new(
        format!("run:{index}"),
        heading(run.start, now).to_lowercase(),
    );
    sheet.group(
        match &run.by {
            RunBy::Automatic => "on its own".to_string(),
            RunBy::Qol => "by you".to_string(),
            RunBy::Person(name) => format!("by {name}"),
        },
        "what this run changed.",
    );
    if !run.groups.is_empty() {
        sheet.row(
            Row::new("updated", "Updated")
                .value(plural(run.upgraded, "package", "packages"))
                .open(packages_id(index)),
        );
    }
    if run.added > 0 {
        let row = Row::new("added", "Added").value(plural(run.added, "package", "packages"));
        sheet.row(match run.added_detail.as_str() {
            "" => row,
            detail => row.detail(detail),
        });
    }
    if let Some(at) = run.bluetooth {
        sheet.row(
            Row::new("bluetooth", "Bluetooth restarted")
                .value(at.format("%H:%M").to_string())
                .tone(Tone::Attention),
        );
    }
    let length = Row::new("took", "Took");
    sheet.row(match run.end {
        Some(end) => length.value(took(run.start, end)),
        None => length.value("still going"),
    });
    if let Some(minutes) = run.after_startup {
        let after = format_duration(minutes.max(0) as u64 * 60);
        sheet.row(Row::new("startup", "After startup").value(after));
    }
    sheet
}

fn packages_id(index: usize) -> String {
    format!("run:{index}:packages")
}

fn packages(index: usize, run: &Run) -> Option<Sheet> {
    if run.groups.is_empty() {
        return None;
    }
    let mut sheet = Sheet::new(packages_id(index), "updated");
    sheet.group("updated", "what this run updated.");
    for (name, count) in &run.groups {
        sheet.row(
            Row::new(format!("group:{name}"), name.as_str())
                .value(plural(*count, "package", "packages")),
        );
    }
    Some(sheet)
}
