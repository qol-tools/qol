use serde_json::json;

use super::*;

#[test]
fn contract_defaults_match_runtime_type() {
    qol_config::validate_contract_defaults_match_type::<ViewerConfig>(CONFIG_CONTRACT)
        .expect("contract defaults must match ViewerConfig");
    let defaults: ViewerConfig = qol_config::typed_defaults_from_contract(CONFIG_CONTRACT)
        .expect("contract defaults must parse");
    assert_eq!(defaults, ViewerConfig::default());
}

#[test]
fn every_wheel_action_round_trips_through_its_contract_option() {
    let cases = [
        (WheelAction::Scroll, "scroll"),
        (WheelAction::ScrollSideways, "scroll_sideways"),
        (WheelAction::Zoom, "zoom"),
        (WheelAction::Step, "step"),
        (WheelAction::Nothing, "nothing"),
    ];
    let spec = qol_config::contract::parse_spec_str(CONFIG_CONTRACT).expect("contract parses");
    for field in ["wheel_plain", "wheel_ctrl", "wheel_shift"] {
        let options = &spec.field(field).expect("wheel field").options;
        assert_eq!(
            options,
            &cases.map(|(_, option)| option.to_string()).to_vec(),
            "{field}"
        );
    }
    for (action, option) in cases {
        assert_eq!(serde_json::to_value(action).unwrap(), json!(option));
        assert_eq!(
            serde_json::from_value::<WheelAction>(json!(option)).unwrap(),
            action
        );
    }
}

#[test]
fn the_default_wheel_scrolls_zooms_with_ctrl_and_goes_sideways_with_shift() {
    let wheel = ViewerConfig::default().wheel;
    assert_eq!(wheel.plain, WheelAction::Scroll);
    assert_eq!(wheel.ctrl, WheelAction::Zoom);
    assert_eq!(wheel.shift, WheelAction::ScrollSideways);
}

#[test]
fn every_default_key_is_one_the_viewer_can_read() {
    let keys = ViewerConfig::default().keys;
    assert!(keys.unreadable().is_empty(), "{:?}", keys.unreadable());
    assert!(keys.lists().iter().all(|list| !list.is_empty()));
}

#[test]
fn a_key_name_the_viewer_cannot_read_is_reported() {
    let keys: KeysConfig =
        serde_json::from_value(json!({"next": ["Right", "Ctrl+Nope", "Pagedwn"]})).unwrap();
    assert_eq!(keys.unreadable(), vec!["Ctrl+Nope", "Pagedwn"]);
    assert_eq!(keys.previous, previous_keys());
}

#[test]
fn a_config_without_a_section_takes_the_defaults() {
    let bare: ViewerConfig = serde_json::from_value(json!({})).unwrap();
    assert_eq!(bare, ViewerConfig::default());
    let partial: ViewerConfig =
        serde_json::from_value(json!({"wheel": {"plain": "step"}, "title_bar": false})).unwrap();
    assert_eq!(partial.wheel.plain, WheelAction::Step);
    assert_eq!(partial.wheel.ctrl, WheelAction::Zoom);
    assert!(!partial.title_bar);
}
