use store::{Config, ConfigError, Theme};

#[test]
fn missing_file_gives_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let c = Config::load_or_default(&dir.path().join("config.toml")).unwrap();
    assert_eq!(c, Config::default());
    assert_eq!(c.base_url, "http://127.0.0.1:8787");
}

/// A config.toml from 0.2.0 has no `close_to_tray`: closing then keeps Shenavar in the tray.
#[test]
fn older_config_closes_to_the_tray() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "schema_version = 1\nstart_hidden = false\n").unwrap();
    let c = Config::load_or_default(&path).unwrap();
    assert!(c.close_to_tray);
    assert!(!c.close_hint_shown);
}

#[test]
fn save_then_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/config.toml");
    let c = Config {
        username: Some("punctual".into()),
        holidays: vec!["1405/07/06".into()],
        theme: Theme::Dark,
        ..Config::default()
    };
    c.save(&path).unwrap();
    assert_eq!(Config::load_or_default(&path).unwrap(), c);
}

#[test]
fn config_file_has_no_password_field() {
    let text = toml::to_string(&Config::default()).unwrap();
    assert!(!text.to_lowercase().contains("password"));
    assert!(text.contains("schema_version = 1"));
}

#[test]
fn newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "schema_version = 99\n").unwrap();
    assert!(matches!(
        Config::load_or_default(&path),
        Err(ConfigError::TooNew(99))
    ));
}

#[test]
fn unknown_keys_are_kept_out_but_do_not_fail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "schema_version = 1\nsome_future_key = true\nusername = \"x\"\n",
    )
    .unwrap();
    assert_eq!(
        Config::load_or_default(&path).unwrap().username.as_deref(),
        Some("x")
    );
}

#[test]
fn rule_overrides_round_trip_and_stay_out_when_unset() {
    use domain::Weekday;
    use store::PolicyOverrides;
    let text = toml::to_string(&Config::default()).unwrap();
    assert!(
        !text.contains("[policy]"),
        "no table while nothing is changed"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let c = Config {
        utc_offset_minutes: Some(210),
        women_day: true,
        policy: PolicyOverrides {
            count_until: Some(19 * 60),
            work_days: Some(vec![Weekday::Saturday, Weekday::Sunday]),
            sick_days_per_year: Some(5),
            ..PolicyOverrides::default()
        },
        ..Config::default()
    };
    c.save(&path).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("[policy]") && saved.contains("count_until = 1140"));
    assert!(!saved.contains("core_start"), "only what changed: {saved}");
    assert_eq!(Config::load_or_default(&path).unwrap(), c);
}
