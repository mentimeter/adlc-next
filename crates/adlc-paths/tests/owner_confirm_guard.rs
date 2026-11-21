use adlc_paths::shell::reserved_signing;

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
