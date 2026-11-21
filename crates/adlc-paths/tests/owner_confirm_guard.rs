use adlc_paths::shell::{names_setting_only_as_data, reserved_signing};

#[test]
fn git_options_do_not_lift_the_setting_name_guard() {
    assert!(names_setting_only_as_data(
        "git diff | grep planReview.team"
    ));
    for command in [
        "git grep -Oecho approval.express",
        "git diff --stat | grep planReview.team",
        "gh issue list --search approval.express",
    ] {
        assert!(!names_setting_only_as_data(command), "{command}");
    }
}

#[test]
fn sourced_variables_cannot_hide_a_settings_change() {
    assert!(reserved_signing(
        r#". ./v.sh; adlc-next settings set "$K" "$V""#
    ));
}

#[test]
fn inherited_setting_value_is_denied() {
    assert!(reserved_signing(
        r#"adlc-next settings set owner.away "$V""#
    ));
}

#[test]
fn inherited_setting_key_is_denied() {
    assert!(reserved_signing(r#"adlc-next settings set "$K" on"#));
}

#[test]
fn stop_with_a_variable_remains_denied() {
    assert!(reserved_signing(r#"adlc-next stop "$R""#));
}

#[test]
fn unassigned_status_argument_is_allowed() {
    assert!(!reserved_signing(r#"adlc-next status --run "$RUN""#));
}

#[test]
fn unknown_variable_verb_is_denied() {
    assert!(reserved_signing("adlc-next $X"));
}

#[test]
fn known_and_unknown_values_are_denied_for_acting_verbs() {
    for command in [
        r#"V=on; adlc-next settings set owner.away "$V""#,
        r#"read V; adlc-next init "$V""#,
        r#"adlc-next done "$V""#,
        r#"adlc-next unknown "$V""#,
        r#"adlc-next answer handover-step "$V""#,
    ] {
        assert!(reserved_signing(command), "{command}");
    }
}

#[test]
fn read_only_verbs_allow_unknown_values_but_keep_reserved_value_checks() {
    for command in [
        r#"read V; adlc-next status --run "$V""#,
        r#". ./v.sh; adlc-next status --run "$RUN""#,
        r#"adlc-next why "$V""#,
        r#"adlc-next dashboard "$V""#,
        r#"adlc-next dash "$V""#,
        r#"adlc-next report "$V""#,
        r#"adlc-next version "$V""#,
        r#"adlc-next --version "$V""#,
        r#"adlc-next -V "$V""#,
        r#"adlc-next help "$V""#,
        r#"adlc-next --help "$V""#,
        r#"adlc-next -h "$V""#,
    ] {
        assert!(!reserved_signing(command), "{command}");
    }
    assert!(reserved_signing(r#"V=approve; adlc-next status "$V""#));
}

#[test]
fn variable_arguments_do_not_hide_the_adlc_verb() {
    assert!(!reserved_signing("adlc-next status --run \"$RUN\""));
    for command in [
        "adlc-next $VERB",
        "A=approve; adlc-next $A",
        "A=stop; adlc-next $A",
        "A=approve; adlc-next status $A",
        "adlc-next --session $SESSION --chat",
        "adlc-next --run $RUN status",
        "A='text approve'; adlc-next status $A",
        "adlc-next status $(echo value)",
        "adlc-next status `echo value`",
    ] {
        assert!(reserved_signing(command), "{command}");
    }
}
