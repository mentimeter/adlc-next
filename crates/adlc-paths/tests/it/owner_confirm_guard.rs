use adlc_paths::shell::{names_setting_only_as_data, reserved_signing};

#[test]
fn git_options_do_not_lift_the_setting_name_guard() {
    assert!(names_setting_only_as_data(
        "git diff | grep planReview.team"
    ));
    for command in [
        "git grep -Oecho approval.express",
        "git diff --stat | grep planReview.team",
    ] {
        assert!(!names_setting_only_as_data(command), "{command}");
    }
}

#[test]
fn github_list_searches_name_a_setting_only_as_data() {
    for command in [
        "gh issue list --search approval.express",
        "gh issue list -S planReview.team --state all --limit 5",
        "gh pr list --search=owner.away --json number,title --jq '.[].title'",
        "gh issue list --search approval.express | grep approval.express",
    ] {
        assert!(names_setting_only_as_data(command), "{command}");
    }
}

#[test]
fn github_writes_and_other_calls_keep_the_setting_name_guard() {
    for command in [
        "gh issue list --search approval.express --web",
        "gh issue list -w --search approval.express",
        "gh issue list --search",
        "gh issue list approval.express",
        "gh issue create --title approval.express",
        "gh issue comment 1 --body approval.express",
        "gh api repos/o/r/issues -f title=approval.express",
        "gh search issues approval.express",
        "gh issue list --search \"$Q\" approval.express",
        "gh issue list --search approval.express > out.txt",
        "gh issue list --search approval.express; adlc-next settings set approval.express true",
        "gh issue list --search approval.express && adlc-next settings set owner.away 10m",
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
fn interactive_dashboard_is_reserved_but_snapshots_are_allowed() {
    for command in [
        "adlc-next dashboard",
        "adlc-next dash --all",
        "adlc-next --run T dashboard",
        "sh -c 'adlc-next dash'",
        r#"python3 -c 'import subprocess; subprocess.run(["adlc-next", "dashboard"])'"#,
        "$(printf adlc-next) dashboard",
        "\"$(command -v adlc-next)\" dash",
    ] {
        assert!(reserved_signing(command), "{command}");
    }
    for command in [
        "adlc-next dashboard --once",
        "adlc-next dash --json",
        "adlc-next dash --all --once --ascii",
        // Mentions that run nothing stay allowed.
        r#"git commit -m "docs: explain the adlc-next dashboard" -- docs/a.md"#,
        r#"echo "adlc-next dash shows runs""#,
    ] {
        assert!(!reserved_signing(command), "{command}");
    }
}

#[test]
fn unassigned_status_argument_is_denied() {
    assert!(reserved_signing(r#"adlc-next status --run "$RUN""#));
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
fn stateful_or_externally_dependent_verbs_deny_variables() {
    let commands = [
        r#"read V; adlc-next status --run "$V""#,
        r#". ./v.sh; adlc-next status --run "$RUN""#,
        r#"adlc-next why "$V""#,
        r#"adlc-next dashboard "$V""#,
        r#"adlc-next dash "$V""#,
        r#"adlc-next report "$V""#,
        r#"adlc-next report --run "$RUN""#,
        r#"adlc-next --run "$RUN" report"#,
        r#"adlc-next version "$V""#,
    ];
    let allowed: Vec<_> = commands
        .into_iter()
        .filter(|command| !reserved_signing(command))
        .collect();
    assert!(allowed.is_empty(), "unexpectedly allowed: {allowed:?}");
    assert!(reserved_signing(r#"V=approve; adlc-next status "$V""#));
}

#[test]
fn early_help_and_version_options_allow_unknown_variables() {
    for command in [
        r#"adlc-next --version "$V""#,
        r#"adlc-next -V "$V""#,
        r#"adlc-next help "$V""#,
        r#"read V; adlc-next help "$V""#,
        r#"adlc-next --help "$V""#,
        r#"adlc-next -h "$V""#,
    ] {
        assert!(!reserved_signing(command), "{command}");
    }
}

#[test]
fn variable_arguments_do_not_hide_the_adlc_verb() {
    assert!(reserved_signing("adlc-next status --run \"$RUN\""));
    assert!(!reserved_signing("adlc-next help \"$X\""));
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

#[test]
fn the_run_list_is_allowed_with_literal_words_only() {
    for command in ["adlc-next runs", "adlc-next runs | head -c 4000"] {
        assert!(!reserved_signing(command), "{command}");
    }
    for command in [r#"adlc-next runs "$V""#, "adlc-next $X runs"] {
        assert!(reserved_signing(command), "{command}");
    }
}
