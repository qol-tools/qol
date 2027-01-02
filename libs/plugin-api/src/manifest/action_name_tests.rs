use super::testing::check_action_names;
use super::{PluginManifest, Seen};

const HEAD: &str = r#"
[plugin]
id = "qol-demo"
name = "Demo"
description = "Demo"
version = "0.1.0"

[runtime]
command = "qol-demo"

[menu]
label = "Demo"
items = []
"#;

fn manifest(actions: &str) -> PluginManifest {
    PluginManifest::parse_and_validate(&format!("{HEAD}\n{actions}")).expect("manifest loads")
}

fn labels(manifest: &PluginManifest) -> Vec<String> {
    manifest
        .executable_actions()
        .into_iter()
        .map(|action| action.label)
        .collect()
}

fn switch(verb: &str) -> String {
    format!(
        r#"
[action.flip]
label = "Old"
verb = "{verb}"
thing = "lamp"
switch = {{ on = "lit", off = "dark" }}

[action.lit]
label = "Old on"

[action.dark]
label = "Old off"
"#
    )
}

#[test]
fn a_host_names_an_action_from_its_parts() {
    let cases = [
        ("clear", "clipboard history", "Clear clipboard history"),
        ("turn-up", "volume", "Turn volume up"),
        (
            "move-to-left-display",
            "window",
            "Move window to left display",
        ),
        ("switch-to", " next window ", "Switch to next window"),
    ];
    for (verb, thing, expected) in cases {
        let manifest = manifest(&format!(
            "[action.go]\nlabel = \"Old\"\nverb = \"{verb}\"\nthing = \"{thing}\"\n"
        ));
        assert_eq!(labels(&manifest), [expected]);
    }
}

#[test]
fn a_switch_names_itself_and_both_sides_from_one_thing() {
    let cases = [
        ("toggle", ["Toggle lamp", "Turn lamp on", "Turn lamp off"]),
        (
            "toggle-mute",
            ["Toggle lamp mute", "Mute lamp", "Unmute lamp"],
        ),
    ];
    for (verb, expected) in cases {
        assert_eq!(labels(&manifest(&switch(verb))), expected);
    }
}

#[test]
fn a_side_that_ran_says_the_state_it_left() {
    let cases = [
        ("toggle", ["Lamp on", "Lamp off"]),
        ("toggle-mute", ["Lamp mute on", "Lamp mute off"]),
    ];
    for (verb, expected) in cases {
        let manifest = manifest(&switch(verb));
        let sides = manifest.actions["flip"].switch.clone().unwrap();
        for (side, state) in [&sides.on, &sides.off].into_iter().zip(expected) {
            let result = manifest.action_result(side).expect(verb);
            assert_eq!(result.done, state);
            assert_eq!(result.seen, Seen::Hidden);
        }
    }
}

#[test]
fn the_verb_answers_whether_its_result_shows_until_the_action_says_why_not() {
    let hidden = "result = { seen = \"hidden\", why = \"nothing moves\" }";
    let shown = "result = { seen = \"on-screen\", why = \"a picture opens\" }";
    let cases = [
        ("open", "", Seen::OnScreen, "Opened lamp"),
        ("restore", "", Seen::IfFound, "Restored lamp"),
        ("reload", "", Seen::Hidden, "Reloaded lamp"),
        ("brighten", "", Seen::Hidden, "Lamp brighter"),
        ("switch-to", hidden, Seen::Hidden, "Switched to lamp"),
        ("take", shown, Seen::OnScreen, "Took lamp"),
    ];
    for (verb, result, seen, done) in cases {
        let manifest = manifest(&format!(
            "[action.go]\nlabel = \"Old\"\nverb = \"{verb}\"\nthing = \"lamp\"\n{result}\n"
        ));
        let answer = manifest.action_result("go").expect(verb);
        assert_eq!((answer.seen, answer.done.as_str()), (seen, done), "{verb}");
    }
}

#[test]
fn a_result_is_refused_without_a_why_or_when_the_verb_already_gives_it() {
    let cases = [
        ("seen = \"on-screen\", why = \" \"", "without a why"),
        ("seen = \"hidden\", why = \"no window\"", "already gives"),
    ];
    for (result, expected) in cases {
        let error = PluginManifest::parse_and_validate(&format!(
            "{HEAD}\n[action.go]\nlabel = \"Reload lamp\"\nverb = \"reload\"\nthing = \"lamp\"\nresult = {{ {result} }}\n"
        ))
        .expect_err(result);
        let error = format!("{error:#}");
        assert!(error.contains(expected), "{result}: {error}");
    }
}

#[test]
fn a_host_falls_back_to_the_label_when_it_cannot_build_a_name() {
    let cases = [
        "",
        "verb = \"teleport\"\nthing = \"window\"\n",
        "verb = \"open\"\n",
        "verb = \"open\"\nthing = \" \"\n",
        "thing = \"window\"\n",
    ];
    for parts in cases {
        let manifest = manifest(&format!("[action.go]\nlabel = \"Old name\"\n{parts}"));
        assert_eq!(labels(&manifest), ["Old name"], "{parts}");
    }
    assert_eq!(
        labels(&manifest(&switch("teleport"))),
        ["Old", "Old on", "Old off"]
    );
}

#[test]
fn a_shipped_manifest_is_refused_when_its_names_do_not_follow_from_the_parts() {
    let cases = [
        (
            "label = \"Old\"\nverb = \"teleport\"\nthing = \"window\"",
            "does not list",
        ),
        ("label = \"Open\"\nverb = \"open\"", "needs both"),
        (
            "label = \"Open\"\nverb = \"open\"\nthing = \" \"",
            "needs both",
        ),
        ("label = \"Window\"\nthing = \"window\"", "needs both"),
        (
            "label = \"Open it\"\nverb = \"open\"\nthing = \"window\"",
            "read \"Open window\"",
        ),
        (
            "label = \"Toggle lamp\"\nverb = \"toggle\"\nthing = \"lamp\"",
            "a switch",
        ),
        (
            "label = \"Turn lamp on\"\nverb = \"turn-on\"\nthing = \"lamp\"",
            "needs a switch action",
        ),
    ];
    for (parts, expected) in cases {
        let error = check_action_names(&manifest(&format!("[action.go]\n{parts}\n")))
            .expect_err(parts)
            .to_string();
        assert!(error.contains(expected), "{parts}: {error}");
    }
    let error = check_action_names(&manifest(&switch("open"))).unwrap_err();
    assert!(error.to_string().contains("a switch"), "{error}");
    let error = check_action_names(&manifest(
        &switch("toggle").replace("\"Old\"", "\"Toggle lamp\""),
    ))
    .unwrap_err();
    assert!(error.to_string().contains("Turn lamp on"), "{error}");
}

#[test]
fn a_manifest_that_gives_only_labels_still_passes() {
    check_action_names(&manifest("[action.go]\nlabel = \"Anything\"\n"))
        .expect("an outside plugin keeps its own names");
}

#[test]
fn an_action_no_key_runs_may_turn_one_of_many_things_on() {
    check_action_names(&manifest(
        "[action.go]\nlabel = \"Turn a light on\"\nverb = \"turn-on\"\nthing = \"a light\"\nhotkey = false\n",
    ))
    .expect("the side verb stands alone when it takes input");
}

#[test]
fn the_verb_says_what_a_held_key_does() {
    let daemon =
        "[daemon]\nenabled = true\ncommand = \"qol-demo\"\nsocket = \"/tmp/qol-demo.sock\"\n";
    let held = "continuous = true\nwhile_held = true";
    let cases = [
        ("open", "Open lamp", "", None),
        ("brighten", "Brighten lamp", "continuous = true", None),
        ("glide-up", "Glide lamp up", held, None),
        ("brighten", "Brighten lamp", "", Some("is continuous")),
        (
            "open",
            "Open lamp",
            "continuous = true",
            Some("is continuous"),
        ),
        ("brighten", "Brighten lamp", held, Some("is while_held")),
        (
            "glide-up",
            "Glide lamp up",
            "continuous = true",
            Some("is while_held"),
        ),
    ];
    for (verb, label, keys, expected) in cases {
        let checked = check_action_names(&manifest(&format!(
            "[action.go]\nlabel = \"{label}\"\nverb = \"{verb}\"\nthing = \"lamp\"\n{keys}\n{daemon}"
        )));
        let Some(expected) = expected else {
            checked.expect(verb);
            continue;
        };
        let error = checked.expect_err(verb).to_string();
        assert!(error.contains(expected), "{verb} {keys}: {error}");
    }
}
