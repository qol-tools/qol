use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

const GROUP: &str = "[Desktop Entry]";
const SUFFIX: &str = ".desktop";
const APPLICATION: &str = "Application";
const USER_APPLICATIONS: &str = ".local/share/applications";
const SYSTEM_APPLICATIONS: [&str; 2] = ["/usr/local/share/applications", "/usr/share/applications"];
const ENV_LAUNCHER: &str = "env";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) program: Option<String>,
    pub(super) wm_class: Option<String>,
    pub(super) system: bool,
}

pub(super) fn application_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    home.map(|home| home.join(USER_APPLICATIONS))
        .into_iter()
        .chain(SYSTEM_APPLICATIONS.iter().map(PathBuf::from))
        .collect()
}

pub(super) fn listed(dirs: &[PathBuf], id: &str) -> bool {
    dirs.iter()
        .any(|dir| dir.join(format!("{id}{SUFFIX}")).is_file())
}

pub(super) fn scan(dirs: &[PathBuf]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for dir in dirs {
        let Ok(listing) = fs::read_dir(dir) else {
            continue;
        };
        let system = SYSTEM_APPLICATIONS
            .iter()
            .any(|folder| dir == Path::new(folder));
        let mut files: Vec<(String, PathBuf)> = listing
            .flatten()
            .filter_map(|file| {
                let name = file.file_name().into_string().ok()?;
                let id = name.strip_suffix(SUFFIX)?.to_string();
                Some((id, file.path()))
            })
            .collect();
        files.sort();
        for (id, path) in files {
            if entries
                .iter()
                .any(|entry| entry.id == id && entry.system == system)
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            entries.extend(parse(&id, &text).map(|entry| Entry { system, ..entry }));
        }
    }
    entries
}

pub(super) fn parse(id: &str, text: &str) -> Option<Entry> {
    let mut in_group = false;
    let mut name = None;
    let mut exec = None;
    let mut wm_class = None;
    let mut kind = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_group = line == GROUP;
            continue;
        }
        if !in_group {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" if name.is_none() => name = Some(value),
            "Exec" if exec.is_none() => exec = Some(value),
            "StartupWMClass" if wm_class.is_none() => wm_class = Some(value),
            "Type" if kind.is_none() => kind = Some(value),
            "Hidden" if value == "true" => return None,
            _ => {}
        }
    }
    let name = name.filter(|name| !name.is_empty())?;
    (kind == Some(APPLICATION)).then(|| Entry {
        id: id.to_string(),
        name: name.to_string(),
        program: exec.and_then(exec_program),
        wm_class: wm_class
            .filter(|class| !class.is_empty())
            .map(str::to_string),
        system: false,
    })
}

fn exec_program(exec: &str) -> Option<String> {
    words(exec)
        .into_iter()
        .find(|word| word != ENV_LAUNCHER && !is_assignment(word))
        .filter(|word| !word.is_empty() && !word.starts_with('%'))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

pub(super) fn locate(program: &str, search_path: &OsStr, home: Option<&Path>) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    std::env::split_paths(search_path)
        .filter(|dir| dir.is_absolute())
        .filter(|dir| !home.is_some_and(|home| dir.starts_with(home)))
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

pub(super) fn command_of(
    entry: &Entry,
    exe: &Path,
    search_path: &OsStr,
    home: Option<&Path>,
) -> String {
    match &entry.program {
        Some(program) => locate(program, search_path, home)
            .map_or_else(|| program.clone(), |path| path.display().to_string()),
        None => exe.display().to_string(),
    }
}

pub(super) fn identify<'a>(
    entries: &'a [Entry],
    exe: &Path,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Option<&'a Entry> {
    let folder = exe.parent()?;
    let by_program = entries.iter().find(|entry| {
        entry
            .program
            .as_deref()
            .and_then(&resolve)
            .is_some_and(|program| program.parent() == Some(folder))
    });
    by_program.or_else(|| {
        let file = exe.file_name()?.to_str()?.to_lowercase();
        entries.iter().filter(|entry| entry.system).find(|entry| {
            entry.id.to_lowercase() == file
                || entry
                    .wm_class
                    .as_deref()
                    .is_some_and(|class| class.to_lowercase() == file)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISCORD: &str = "[Desktop Entry]\nName=Discord\nStartupWMClass=discord\n\
                           Exec=/usr/bin/discord\nType=Application\nPath=/usr/bin\n";

    fn entry(id: &str, program: Option<&str>, wm_class: Option<&str>) -> Entry {
        Entry {
            id: id.into(),
            name: id.to_uppercase(),
            program: program.map(str::to_string),
            wm_class: wm_class.map(str::to_string),
            system: true,
        }
    }

    fn resolves(
        pairs: &'static [(&'static str, &'static str)],
    ) -> impl Fn(&str) -> Option<PathBuf> {
        move |program: &str| {
            pairs
                .iter()
                .find(|(from, _)| *from == program)
                .map(|(_, to)| PathBuf::from(to))
        }
    }

    #[test]
    fn a_desktop_file_gives_its_name_program_and_window_class() {
        let parsed = parse("discord", DISCORD).expect("an application entry");

        assert_eq!(parsed.id, "discord");
        assert_eq!(parsed.name, "Discord");
        assert_eq!(parsed.program.as_deref(), Some("/usr/bin/discord"));
        assert_eq!(parsed.wm_class.as_deref(), Some("discord"));
    }

    #[test]
    fn only_the_main_group_and_the_unlocalised_name_count() {
        let text = "[Desktop Entry]\nName[de]=Deutsch\nName=Plain\nType=Application\nExec=/a/b\n\
                    [Desktop Action new]\nName=Other\nExec=/c/d\nStartupWMClass=other\n";

        let parsed = parse("x", text).expect("an application entry");

        assert_eq!(parsed.name, "Plain");
        assert_eq!(parsed.program.as_deref(), Some("/a/b"));
        assert_eq!(parsed.wm_class, None);
    }

    #[test]
    fn a_hidden_nameless_or_non_application_file_is_no_entry() {
        let cases = [
            "[Desktop Entry]\nName=A\nType=Application\nHidden=true\n",
            "[Desktop Entry]\nType=Application\nExec=/a\n",
            "[Desktop Entry]\nName=\nType=Application\n",
            "[Desktop Entry]\nName=A\nType=Link\nURL=x\n",
            "[Desktop Entry]\nName=A\n",
            "Name=A\nType=Application\n",
            "",
        ];
        for text in cases {
            assert_eq!(parse("x", text), None, "text: {text:?}");
        }
    }

    #[test]
    fn the_exec_program_is_the_first_word_past_env_and_assignments() {
        let cases = [
            ("/usr/bin/discord", Some("/usr/bin/discord")),
            ("/usr/bin/discord %U", Some("/usr/bin/discord")),
            ("\"/opt/My App/app\" --flag %F", Some("/opt/My App/app")),
            ("env A=1 B_2=x /opt/app/app --x", Some("/opt/app/app")),
            ("A=1 slack", Some("slack")),
            ("env", None),
            ("", None),
            ("%U", None),
            ("\"\"", None),
            ("\"a \\\" b\" c", Some("a \" b")),
        ];
        for (exec, program) in cases {
            assert_eq!(exec_program(exec).as_deref(), program, "exec: {exec:?}");
        }
    }

    #[test]
    fn the_application_folders_are_the_user_one_then_the_two_system_ones() {
        let dirs = application_dirs(Some(Path::new("/home/a")));

        assert_eq!(
            dirs,
            [
                PathBuf::from("/home/a/.local/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/usr/share/applications"),
            ]
        );
        assert_eq!(application_dirs(None).len(), 2);
    }

    #[test]
    fn an_exec_program_in_the_apps_folder_identifies_it() {
        let entries = [
            entry("other", Some("/usr/bin/other"), None),
            entry("slack", Some("/usr/bin/slack"), None),
        ];
        let resolve = resolves(&[
            ("/usr/bin/other", "/usr/bin/other"),
            ("/usr/bin/slack", "/usr/lib/slack/slack"),
        ]);

        let found = identify(&entries, Path::new("/usr/lib/slack/chrome-run"), resolve);

        assert_eq!(found.map(|entry| entry.id.as_str()), Some("slack"));
    }

    #[test]
    fn a_launcher_script_elsewhere_is_found_by_window_class_or_by_file_id() {
        let by_class = [
            entry("other", Some("/usr/bin/other"), Some("other")),
            entry("chat", Some("/usr/bin/discord"), Some("discord")),
        ];
        let by_id = [entry("discord", Some("/usr/bin/discord"), None)];
        let nothing = resolves(&[("/usr/bin/discord", "/usr/bin/discord")]);
        let exe = Path::new("/home/a/.config/discord/app-1.0.1/Discord");

        assert_eq!(
            identify(&by_class, exe, &nothing).map(|entry| entry.id.as_str()),
            Some("chat")
        );
        assert_eq!(
            identify(&by_id, exe, &nothing).map(|entry| entry.id.as_str()),
            Some("discord")
        );
    }

    #[test]
    fn a_name_match_needs_an_entry_from_a_system_folder() {
        let mine = Entry {
            system: false,
            ..entry("discord", Some("/usr/bin/sudo"), Some("discord"))
        };
        let nothing = resolves(&[("/usr/bin/sudo", "/usr/bin/sudo")]);
        let exe = Path::new("/home/a/.config/discord/app-1.0.1/Discord");

        assert_eq!(identify(std::slice::from_ref(&mine), exe, &nothing), None);
        assert_eq!(
            identify(
                &[mine, entry("discord", Some("/usr/bin/discord"), None)],
                exe,
                &nothing
            )
            .and_then(|found| found.program.as_deref()),
            Some("/usr/bin/discord")
        );
    }

    #[test]
    fn the_program_match_wins_over_the_name_match() {
        let entries = [
            entry("discord", Some("/usr/bin/discord"), Some("discord")),
            entry("custom", Some("/opt/app/Discord"), None),
        ];
        let resolve = resolves(&[
            ("/usr/bin/discord", "/usr/bin/discord"),
            ("/opt/app/Discord", "/opt/app/Discord"),
        ]);

        let found = identify(&entries, Path::new("/opt/app/Discord"), resolve);

        assert_eq!(found.map(|entry| entry.id.as_str()), Some("custom"));
    }

    #[test]
    fn an_app_no_entry_names_stays_unidentified() {
        let entries = [entry("other", Some("/usr/bin/other"), Some("other"))];
        let resolve = resolves(&[("/usr/bin/other", "/usr/bin/other")]);

        assert_eq!(
            identify(&entries, Path::new("/opt/stranger/stranger"), resolve),
            None
        );
        assert_eq!(identify(&entries, Path::new("stranger"), |_| None), None);
    }

    #[test]
    fn the_command_is_the_exec_program_path_or_the_exe_when_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("tool"), "x").unwrap();
        let search = std::env::join_paths([dir.path()]).unwrap();
        let exe = Path::new("/opt/app/app");
        let cases = [
            (Some("/usr/bin/discord"), "/usr/bin/discord".to_string()),
            (Some("tool"), dir.path().join("tool").display().to_string()),
            (Some("missing"), "missing".to_string()),
            (None, "/opt/app/app".to_string()),
        ];
        for (program, command) in cases {
            let entry = entry("x", program, None);

            assert_eq!(
                command_of(&entry, exe, &search, None),
                command,
                "program: {program:?}"
            );
        }
    }

    #[test]
    fn a_bare_program_is_never_taken_from_the_home_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let mine = home.join("bin");
        let system = root.path().join("usr-bin");
        for dir in [&mine, &system] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("tool"), "x").unwrap();
        }
        let search = std::env::join_paths([&mine, &system]).unwrap();

        assert_eq!(
            locate("tool", &search, Some(&home)),
            Some(system.join("tool"))
        );
        assert_eq!(locate("tool", &search, None), Some(mine.join("tool")));
        assert_eq!(locate("tool", &search, Some(root.path())), None);
    }

    #[test]
    fn a_scan_reads_each_id_from_the_first_folder_that_has_it() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(
            first.join("a.desktop"),
            "[Desktop Entry]\nName=First A\nType=Application\n",
        )
        .unwrap();
        fs::write(
            second.join("a.desktop"),
            "[Desktop Entry]\nName=Second A\nType=Application\n",
        )
        .unwrap();
        fs::write(
            second.join("b.desktop"),
            "[Desktop Entry]\nName=B\nType=Application\n",
        )
        .unwrap();
        fs::write(
            second.join("c.txt"),
            "[Desktop Entry]\nName=C\nType=Application\n",
        )
        .unwrap();
        let dirs = [first.clone(), second.clone(), root.path().join("missing")];

        let names: Vec<(String, String)> = scan(&dirs)
            .into_iter()
            .map(|entry| (entry.id, entry.name))
            .collect();

        assert_eq!(
            names,
            [
                ("a".to_string(), "First A".to_string()),
                ("b".to_string(), "B".to_string())
            ]
        );
        assert!(listed(&dirs, "a"));
        assert!(listed(&dirs, "b"));
        assert!(!listed(&dirs, "c"));
        assert!(!listed(&dirs, "missing"));
    }
}
