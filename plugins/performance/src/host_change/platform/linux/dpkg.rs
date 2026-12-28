use std::io;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Diversion {
    None,
    Ours,
    Other,
}

const NO_DPKG: &str = "This computer has no dpkg, so qol cannot move the launcher aside safely.";

pub(super) fn diversion(launcher: &str, real: &str) -> Result<Diversion, String> {
    let (success, list) = run("dpkg-divert", &["--list", launcher])?;
    checked_diversion(success, &list, launcher, real)
}

fn checked_diversion(
    success: bool,
    list: &str,
    launcher: &str,
    real: &str,
) -> Result<Diversion, String> {
    if !success {
        return Err(format!(
            "dpkg-divert could not check {launcher}. Nothing was changed."
        ));
    }
    Ok(classify(list, launcher, real))
}

pub(super) fn owns(launcher: &str) -> Result<bool, String> {
    let (success, output) = run("dpkg", &["-S", launcher])?;
    Ok(success && package_owns(&output, launcher))
}

fn run(program: &str, args: &[&str]) -> Result<(bool, String), String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => NO_DPKG.to_string(),
            _ => {
                log::warn!("cannot run {program}: {error}");
                format!("qol cannot run {program} to check the launcher.")
            }
        })?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    ))
}

fn classify(list: &str, launcher: &str, real: &str) -> Diversion {
    let mut found = Diversion::None;
    for line in list.lines().map(str::trim) {
        let (local, rest) = match line.strip_prefix("local diversion of ") {
            Some(rest) => (true, rest),
            None => match line.strip_prefix("diversion of ") {
                Some(rest) => (false, rest),
                None => continue,
            },
        };
        let Some((file, target)) = rest.split_once(" to ") else {
            continue;
        };
        if file != launcher {
            continue;
        }
        if local && target == real {
            found = Diversion::Ours;
        } else {
            return Diversion::Other;
        }
    }
    found
}

fn package_owns(output: &str, launcher: &str) -> bool {
    output.lines().any(|line| {
        line.rsplit_once(": ")
            .is_some_and(|(names, path)| path == launcher && !names.starts_with("diversion by"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCHER: &str = "/usr/bin/discord";
    const REAL: &str = "/usr/bin/discord.qol-real";

    #[test]
    fn a_failed_probe_does_not_mean_no_diversion() {
        assert!(checked_diversion(false, "", LAUNCHER, REAL).is_err());
        assert_eq!(
            checked_diversion(true, "", LAUNCHER, REAL),
            Ok(Diversion::None)
        );
    }

    #[test]
    fn the_diversion_list_says_whose_move_it_is() {
        let cases = [
            ("empty", "", Diversion::None),
            (
                "ours",
                "local diversion of /usr/bin/discord to /usr/bin/discord.qol-real\n",
                Diversion::Ours,
            ),
            (
                "local but elsewhere",
                "local diversion of /usr/bin/discord to /usr/bin/discord.real\n",
                Diversion::Other,
            ),
            (
                "a package diversion",
                "diversion of /usr/bin/discord to /usr/bin/discord.distrib by captain\n",
                Diversion::Other,
            ),
            (
                "another file",
                "diversion of /usr/bin/other to /usr/bin/other.distrib by captain\n",
                Diversion::None,
            ),
            (
                "ours among others",
                "diversion of /usr/bin/x to /usr/bin/x.y by z\nlocal diversion of /usr/bin/discord to /usr/bin/discord.qol-real\n",
                Diversion::Ours,
            ),
            ("noise", "dpkg-divert: warning: something\n", Diversion::None),
        ];
        for (label, list, expected) in cases {
            assert_eq!(classify(list, LAUNCHER, REAL), expected, "case: {label}");
        }
    }

    #[test]
    fn a_package_owns_the_file_only_when_dpkg_names_it_as_a_plain_owner() {
        let cases = [
            ("owned", "discord: /usr/bin/discord\n", true),
            ("two owners", "pkg-a, pkg-b: /usr/bin/discord\n", true),
            (
                "another file",
                "discord: /usr/share/discord/Discord\n",
                false,
            ),
            (
                "only a diversion note",
                "diversion by captain from: /usr/bin/discord\n",
                false,
            ),
            ("empty", "", false),
        ];
        for (label, output, expected) in cases {
            assert_eq!(package_owns(output, LAUNCHER), expected, "case: {label}");
        }
    }
}
