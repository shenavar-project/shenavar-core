use rules::Policy;

#[test]
fn policy_toml_matches_defaults() {
    let file: Policy =
        toml::from_str(include_str!("../../../policy.toml")).expect("policy.toml parses");
    assert_eq!(file, Policy::default());
}

#[test]
fn bad_clock_value_is_rejected() {
    let src = include_str!("../../../policy.toml").replace("\"10:00\"", "\"10h\"");
    assert!(toml::from_str::<Policy>(&src).is_err());
}
