use adlc_paths::shell::{names_setting_only_as_data, reserved_signing};

/// Groups of commands with whether each one names a setting only as data.
const SETTING_AS_DATA: &[(&str, bool, &[&str])] = &[
    (
        "a read that names a setting",
        true,
        &[
            "git diff | grep planReview.team",
            "gh issue list --search approval.express",
            "gh issue list -S planReview.team --state all --limit 5",
            "gh pr list --search=owner.away --json number,title --jq '.[].title'",
            "gh issue list --search approval.express | grep approval.express",
        ],
    ),
    (
        "git options do not lift the setting-name guard",
        false,
        &[
            "git grep -Oecho approval.express",
            "git diff --stat | grep planReview.team",
        ],
    ),
    (
        "GitHub writes and other calls keep the setting-name guard",
        false,
        &[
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
        ],
    ),
];

#[test]
fn only_reads_name_a_setting_only_as_data() {
    let failures: Vec<String> = SETTING_AS_DATA
        .iter()
        .flat_map(|(group, want, commands)| {
            commands
                .iter()
                .filter(move |command| names_setting_only_as_data(command) != *want)
                .map(move |command| format!("{group}: {command:?} should give {want}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Groups of `adlc-next` commands with whether the owner-confirm guard reserves each.
const RESERVED: &[(&str, bool, &[&str])] = &[
    (
        "variables cannot hide a settings change, a stop or an acting verb",
        true,
        &[
            r#". ./v.sh; adlc-next settings set "$K" "$V""#,
            r#"adlc-next settings set owner.away "$V""#,
            r#"adlc-next settings set "$K" on"#,
            r#"adlc-next stop "$R""#,
            r#"adlc-next status --run "$RUN""#,
            "adlc-next $X",
            r#"V=on; adlc-next settings set owner.away "$V""#,
            r#"read V; adlc-next init "$V""#,
            r#"adlc-next done "$V""#,
            r#"adlc-next unknown "$V""#,
            r#"adlc-next answer handover-step "$V""#,
        ],
    ),
    (
        "stateful or externally dependent verbs deny variables",
        true,
        &[
            r#"read V; adlc-next status --run "$V""#,
            r#". ./v.sh; adlc-next status --run "$RUN""#,
            r#"adlc-next why "$V""#,
            r#"adlc-next dashboard "$V""#,
            r#"adlc-next dash "$V""#,
            r#"adlc-next report "$V""#,
            r#"adlc-next report --run "$RUN""#,
            r#"adlc-next --run "$RUN" report"#,
            r#"adlc-next version "$V""#,
            r#"V=approve; adlc-next status "$V""#,
        ],
    ),
    (
        "variable arguments do not hide the verb",
        true,
        &[
            "adlc-next $VERB",
            "A=approve; adlc-next $A",
            "A=stop; adlc-next $A",
            "A=approve; adlc-next status $A",
            "adlc-next --session $SESSION --chat",
            "adlc-next --run $RUN status",
            "A='text approve'; adlc-next status $A",
            "adlc-next status $(echo value)",
            "adlc-next status `echo value`",
            r#"adlc-next runs "$V""#,
            "adlc-next $X runs",
        ],
    ),
    (
        "the interactive dashboard is reserved",
        true,
        &[
            "adlc-next dashboard",
            "adlc-next dash --all",
            "adlc-next --run T dashboard",
            "sh -c 'adlc-next dash'",
            r#"python3 -c 'import subprocess; subprocess.run(["adlc-next", "dashboard"])'"#,
            "$(printf adlc-next) dashboard",
            "\"$(command -v adlc-next)\" dash",
        ],
    ),
    (
        "dashboard snapshots and mentions that run nothing are allowed",
        false,
        &[
            "adlc-next dashboard --once",
            "adlc-next dash --json",
            "adlc-next dash --all --once --ascii",
            r#"git commit -m "docs: explain the adlc-next dashboard" -- docs/a.md"#,
            r#"echo "adlc-next dash shows runs""#,
        ],
    ),
    (
        "early help and version options allow unknown variables",
        false,
        &[
            r#"adlc-next --version "$V""#,
            r#"adlc-next -V "$V""#,
            r#"adlc-next help "$V""#,
            r#"read V; adlc-next help "$V""#,
            r#"adlc-next --help "$V""#,
            r#"adlc-next -h "$V""#,
            r#"adlc-next help "$X""#,
        ],
    ),
    (
        "the run list is allowed with literal words only",
        false,
        &["adlc-next runs", "adlc-next runs | head -c 4000"],
    ),
];

#[test]
fn the_owner_confirm_guard_reserves_commands_it_cannot_prove_safe() {
    let failures: Vec<String> = RESERVED
        .iter()
        .flat_map(|(group, want, commands)| {
            commands
                .iter()
                .filter(move |command| reserved_signing(command) != *want)
                .map(move |command| format!("{group}: {command:?} should give {want}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
