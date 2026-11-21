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
