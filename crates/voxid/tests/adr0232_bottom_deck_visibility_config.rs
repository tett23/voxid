//! Tests for root ADR 0232: `ui_layout.show_bottom_deck` keeps the deck open for existing
//! configurations and closes it only when there is no `config.toml` yet.

use voxid::config::VoxidConfig;

#[test]
fn adr0232_i4_a1_missing_or_invalid_key_opens_deck() {
    let value: toml::Value =
        toml::from_str(&VoxidConfig::default().to_toml_string().unwrap()).unwrap();
    let parse_with = |edit: &dyn Fn(&mut toml::Table)| {
        let mut edited = value.clone();
        edit(edited.as_table_mut().unwrap());
        VoxidConfig::from_toml_str(&toml::to_string(&edited).unwrap())
            .unwrap()
            .ui_layout
            .show_bottom_deck
    };
    let layout =
        |t: &mut toml::Table| -> toml::Table { t["ui_layout"].as_table().cloned().unwrap() };

    assert!(parse_with(&|t| {
        t.remove("ui_layout");
    }));
    assert!(parse_with(&|t| {
        let mut l = layout(t);
        assert!(l.remove("show_bottom_deck").is_some());
        t.insert("ui_layout".into(), l.into());
    }));
    for (raw, expected) in [
        (toml::Value::String("no".into()), true),
        (toml::Value::Integer(0), true),
        (toml::Value::Boolean(true), true),
        (toml::Value::Boolean(false), false),
    ] {
        assert_eq!(
            parse_with(&|t| {
                let mut l = layout(t);
                l.insert("show_bottom_deck".into(), raw.clone());
                t.insert("ui_layout".into(), l.into());
            }),
            expected,
            "show_bottom_deck = {raw}"
        );
    }

    let mut closed = VoxidConfig::default();
    closed.ui_layout.show_bottom_deck = false;
    assert!(!closed.ui_layout.clamped().show_bottom_deck);
    let text = closed.to_toml_string().unwrap();
    assert!(text.contains("show_bottom_deck = false"));
    assert_eq!(
        VoxidConfig::from_toml_str(&text).unwrap().ui_layout,
        closed.ui_layout
    );
}

#[test]
fn adr0232_i4_a1_first_run_config_differs_only_in_deck_visibility() {
    let mut first_run = VoxidConfig::for_first_run();
    assert!(!first_run.ui_layout.show_bottom_deck);
    assert_ne!(first_run, VoxidConfig::default());
    first_run.ui_layout.show_bottom_deck = true;
    assert_eq!(first_run, VoxidConfig::default());
}
