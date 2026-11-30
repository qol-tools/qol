use super::*;

type Places = &'static [&'static str];

fn abs(path: &str) -> PathBuf {
    if cfg!(windows) && path.starts_with('/') {
        PathBuf::from(format!("C:{path}"))
    } else {
        PathBuf::from(path)
    }
}

fn paths(items: &[&str]) -> Vec<PathBuf> {
    items.iter().map(|item| abs(item)).collect()
}

fn find(
    tool: &str,
    dirs: &[&str],
    known: &[&str],
    extensions: &[&str],
    present: &[&str],
) -> Result<PathBuf, NotFound> {
    let extensions: Vec<String> = extensions
        .iter()
        .map(|extension| extension.to_string())
        .collect();
    let present = paths(present);
    let tool = abs(tool);
    search(
        &tool.to_string_lossy(),
        &paths(dirs),
        &paths(known),
        &extensions,
        |path| present.iter().any(|item| item == path),
    )
}

#[test]
fn the_first_place_that_holds_the_tool_wins_in_search_order() {
    let cases: [(&str, Places, Places, Places, Option<&str>); 7] = [
        (
            "ffmpeg",
            &["/a", "/b"],
            &[],
            &["/a/ffmpeg", "/b/ffmpeg"],
            Some("/a/ffmpeg"),
        ),
        (
            "ffmpeg",
            &["/a", "/b"],
            &[],
            &["/b/ffmpeg"],
            Some("/b/ffmpeg"),
        ),
        (
            "ffmpeg",
            &["bin", "/b"],
            &[],
            &["bin/ffmpeg", "/b/ffmpeg"],
            Some("/b/ffmpeg"),
        ),
        (
            "brew",
            &["/a"],
            &["/opt/homebrew/bin/brew"],
            &["/opt/homebrew/bin/brew"],
            Some("/opt/homebrew/bin/brew"),
        ),
        (
            "brew",
            &["/a"],
            &["relative/brew"],
            &["relative/brew"],
            None,
        ),
        ("/opt/tool", &["/a"], &[], &["/opt/tool"], Some("/opt/tool")),
        ("", &["/a"], &[], &["/a"], None),
    ];
    for (tool, dirs, known, present, expected) in cases {
        let found = find(tool, dirs, known, &[], present).ok();
        assert_eq!(
            found,
            expected.map(abs),
            "{tool} {dirs:?} {known:?} {present:?}"
        );
    }
}

#[test]
fn a_name_without_an_extension_tries_each_listed_extension_in_order() {
    let cases: [(&str, Places, Option<&str>); 4] = [
        ("wt", &["/w/wt.CMD", "/w/wt.EXE"], Some("/w/wt.EXE")),
        ("wt", &["/w/wt"], None),
        ("wt.exe", &["/w/wt.exe"], Some("/w/wt.exe")),
        ("claude", &["/w/claude.CMD"], Some("/w/claude.CMD")),
    ];
    for (tool, present, expected) in cases {
        let found = find(tool, &["/w"], &[], &[".EXE", ".CMD"], present).ok();
        assert_eq!(found, expected.map(abs), "{tool} {present:?}");
    }
}

#[test]
fn not_found_lists_every_place_tried_once_in_order() {
    let missing = find("kitten", &["/a", "/b", "/a"], &["/k/kitten"], &[], &[]).unwrap_err();
    let tried = [
        abs("/a").join("kitten"),
        abs("/b").join("kitten"),
        abs("/k/kitten"),
    ];
    assert_eq!(missing.tried, tried);
    let listed: Vec<String> = tried
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    assert_eq!(
        missing.to_string(),
        format!("kitten is in none of: {}", listed.join(", "))
    );
    let nowhere = find("kitten", &[], &[], &[], &[]).unwrap_err();
    assert!(
        nowhere.to_string().contains("no place to look"),
        "{nowhere}"
    );
}

#[test]
fn a_privileged_tool_is_found_only_at_its_known_absolute_paths() {
    let found = find(
        "pkexec",
        &[],
        &["/usr/bin/pkexec", "/bin/pkexec"],
        &[],
        &["/bin/pkexec"],
    );
    assert_eq!(found, Ok(abs("/bin/pkexec")));
}

#[test]
fn path_dirs_come_before_system_dirs_and_an_unset_path_keeps_the_system_dirs() {
    let system = paths(&["/s1", "/s2"]);
    let path = std::env::join_paths(paths(&["/p1", "/p2"])).unwrap();
    assert_eq!(
        search_dirs(Some(path), system.clone()),
        paths(&["/p1", "/p2", "/s1", "/s2"])
    );
    assert_eq!(search_dirs(None, system.clone()), system);
}

#[cfg(unix)]
#[test]
fn locate_privileged_skips_path_and_system_dirs() {
    assert!(locate("sh").is_ok(), "sh is on PATH or in a system dir");
    let missing = locate_privileged("sh", &[]).unwrap_err();
    assert!(missing.tried.is_empty(), "{:?}", missing.tried);
    let known = [PathBuf::from("/bin/sh")];
    assert_eq!(locate_privileged("sh", &known), Ok(known[0].clone()));
}
