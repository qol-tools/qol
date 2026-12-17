use super::*;

fn ids(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn one_copy_is_the_top_process_of_each_tree() {
    let entry = |pid: u32, parent: u32, exe: &str| ProcessEntry {
        pid,
        parent,
        exe: exe.into(),
    };
    let entries = [
        entry(1, 0, "systemd"),
        entry(10, 1, "Foo"),
        entry(11, 10, "Foo"),
        entry(12, 11, "Foo"),
        entry(13, 10, "helper"),
        entry(14, 13, "Foo"),
        entry(20, 1, "sh"),
        entry(21, 20, "Foo"),
        entry(30, 99, "Foo"),
        entry(40, 1, "Food"),
        entry(50, 1, "AVeryLongProce"),
        entry(51, 1, "AVeryLongProces"),
    ];
    let cases = [
        ("Foo", vec![10, 14, 21, 30]),
        ("Food", vec![40]),
        ("AVeryLongProcessName", vec![51]),
        ("Bar", vec![]),
    ];
    for (process, pids) in cases {
        assert_eq!(top_copies(&entries, process), pids, "process: {process}");
    }
}

#[test]
fn a_copy_lists_the_paths_its_start_named() {
    let cases: [(&[u8], &[&str]); 10] = [
        (b"", &[]),
        (
            b"A=1\0QOL_PERFORMANCE_PATHS=gpu_capture\0",
            &["gpu_capture"],
        ),
        (b"QOL_PERFORMANCE_PATHS=a,b\0", &["a", "b"]),
        (b"QOL_PERFORMANCE_PATHS= a , b ,,\0", &["a", "b"]),
        (b"QOL_PERFORMANCE_PATHS=\0", &[]),
        (b"QOL_PERFORMANCE_PATHS=a,a\0", &["a"]),
        (b"XQOL_PERFORMANCE_PATHS=a\0", &[]),
        (b"QOL_PERFORMANCE_PATH=a\0", &[]),
        (b"A=QOL_PERFORMANCE_PATHS=a", &[]),
        (b"QOL_PERFORMANCE_PATHS=a", &["a"]),
    ];
    for (environ, expected) in cases {
        assert_eq!(
            paths_in(environ),
            ids(expected),
            "environ: {:?}",
            String::from_utf8_lossy(environ)
        );
    }
}

#[test]
fn a_copy_whose_environment_cannot_be_read_is_never_on_a_path() {
    let Launch::Unreadable(reason) = launch_of(u32::MAX) else {
        panic!("a pid that does not exist has no environment");
    };

    assert!(!reason.is_empty());
    assert!(!Launch::Unreadable(reason).includes(crate::apps::GPU_CAPTURE));
}

#[test]
fn this_process_is_listed_as_its_own_copy_with_its_start_time() {
    let pid = std::process::id();
    let own = ProcessEntry {
        pid,
        parent: 0,
        exe: "qolcensus".into(),
    };
    let copies = top_copies(&[own], "qolcensus");

    assert_eq!(copies, vec![pid]);
    assert!(matches!(launch_of(pid), Launch::Paths(_)));
    assert!(qol_process::process_start_time(pid).is_some_and(|started| started > 0));
}
