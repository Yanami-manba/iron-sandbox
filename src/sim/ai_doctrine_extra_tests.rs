use super::*;

#[test]
fn matched_custom_pack_resolves_default_yr_alias_before_vanilla_fallback() {
    let parsed = parse_ai_profile_toml_pack(
        r#"
require_all_types = ["CUSTOM_SIG_YARD"]

[[presets]]
id = "custom_allied_elite"
name_zh = "自定义盟军精锐"
side_index = 0
country_hint = "Americans"
style = "InfantryArmorCombined"
tempo = "T3HighTech"
preferred_units = ["MTNK"]
attack_threshold = 6
cross_subfaction = true
strict_queues = true
[presets.weights]
infantry = 20
light_armor = 35
heavy_armor = 80
artillery = 40
anti_air = 30
fighter = 10
bomber = 10
superweapon = 20
"#,
    )
    .unwrap();
    let leaked = Box::leak(Box::new(leak_custom_pack(parsed)));
    let cat = embedded_ai_catalog();
    // When a custom pack matched `rules`, default `yr_allied_inf_armor` maps into it!
    let matched = find_preset_in_catalog(cat, Some(leaked), "yr_allied_inf_armor")
        .expect("matched custom pack alias");
    assert_eq!(matched.id, "custom_allied_elite");
    assert!(matched.ext.cross_subfaction);
    // When no custom pack matched (`preferred = None`), `yr_allied_inf_armor` stays vanilla!
    let vanilla = find_preset_in_catalog(cat, None, "yr_allied_inf_armor")
        .expect("vanilla fallback");
    assert_eq!(vanilla.id, "yr_allied_inf_armor");
}

#[test]
fn phase3_toml_parser_unicode_duplicates_nesting_and_validation() {
    // 1. \uXXXX Unicode escape decodes properly.
    let ok = parse_ai_profile_toml_pack(
        r#"
require_all_types = ["\u0041\u0042"]
[[presets]]
id = "u_test"
name_zh = "测试"
unit_caps = { TANK = 2, tank = 5 }
"#,
    )
    .unwrap();
    assert_eq!(ok.require_all_types, vec!["AB".to_string()]);
    assert_eq!(ok.presets[0].ext.unit_caps.len(), 1);
    assert_eq!(ok.presets[0].ext.unit_caps[0].max_alive, 5);

    // 2. Duplicate require_all_types rejected.
    assert!(
        parse_ai_profile_toml_pack(
            r#"
require_all_types = ["A", "B"]
require_all_types = ["A"]
"#
        )
        .is_err()
    );

    // 3. scaled_unit_caps without tier keys rejected.
    assert!(
        parse_ai_profile_toml_pack(
            r#"
[[presets]]
id = "s_test"
name_zh = "测试"
scaled_unit_caps = [{ type = "TANK" }]
"#
        )
        .is_err()
    );

    // 4. Empty warhead in [[tuning.warhead_emp_overrides]] rejected.
    assert!(
        parse_ai_profile_toml_pack(
            r#"
[[tuning.warhead_emp_overrides]]
duration = 60
"#
        )
        .is_err()
    );

    // 5. Malformed \u+041 rejected; exact 32-container nesting succeeds while 33 fails with max depth error.
    assert!(parse_ai_profile_toml_pack("require_all_types = [\"\\u+041\"]").is_err());
    let ok_32 = format!("require_all_types = {}{}", "[".repeat(32), "]".repeat(32));
    let err_32 = parse_ai_profile_toml_pack(&ok_32).unwrap_err();
    assert!(
        !err_32.contains("max depth"),
        "32 nested containers must pass depth check, got: {err_32}"
    );
    let deep_33 = format!("require_all_types = {}{}", "[".repeat(33), "]".repeat(33));
    let err_33 = parse_ai_profile_toml_pack(&deep_33).unwrap_err();
    assert!(
        err_33.contains("max depth"),
        "33 nested containers must fail specifically on max depth, got: {err_33}"
    );
}
