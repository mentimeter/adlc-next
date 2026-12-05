//! The opt-in storybook rule pack at static checks (contract 11.2, "Storybook pack").
//!
//! The fixtures are synthetic: a component is a small TSX file and the story build is a
//! short script that fails when a story holds the word `BROKEN`.
use super::{Scenario, refusal, support};
use adlc_packs::{
    manifest,
    steps::{self, Verdict},
};
use serde_json::{Value, json};

const BUTTON: &str = "export const Button = () => <button>Save</button>;\n";
const STORY: &str = "import { Button } from './Button';\nexport default { component: Button };\n";
#[cfg_attr(not(unix), allow(dead_code))]
const BROKEN: &str = "import { Button } from './Button';\nBROKEN\n";

/// A scenario whose base holds `files` and the `packs` value, with the language pack checks
/// replaced by a command that passes.
fn scenario(label: &str, files: &[(&str, &str)], packs: Option<Value>) -> Scenario {
    let s = Scenario::new(label, false, "git --version");
    let mut overrides = serde_json::Map::new();
    for pack in manifest::builtin().unwrap() {
        for check in &pack.static_checks {
            if check.lint.is_none() {
                overrides.insert(format!("{}/{}", pack.id, check.id), json!("git --version"));
            }
        }
    }
    let mut config = json!({"test":{"command":"git --version"},"staticChecks":overrides});
    if let Some(packs) = packs {
        config["packs"] = packs;
    }
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    for (path, text) in files {
        write(&s, path, text);
    }
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    s
}

/// The `packs` value that turns the storybook pack on with `settings`.
fn storybook(settings: Value) -> Option<Value> {
    let mut packs = adlc_packs::rule_packs::recommended().unwrap();
    packs.push("storybook".into());
    Some(json!({"use": packs, "storybook": settings}))
}

fn write(s: &Scenario, path: &str, text: &str) {
    let path = s.top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn check(s: &Scenario) -> Verdict {
    assert_eq!(steps::record_minimal(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
    steps::static_checks(&ctx)
}

/// Run `check` and return the ids of the commands that ran.
fn ran(s: &Scenario) -> (Verdict, Vec<String>) {
    let (verdict, trace) = adlc_packs::trace::recording(|| check(s));
    let ids = trace
        .commands
        .iter()
        .filter_map(|command| command["id"].as_str().map(str::to_owned))
        .collect();
    (verdict, ids)
}

#[test]
fn a_changed_component_without_a_story_fails_static_checks() {
    let s = scenario(
        "storybook-missing",
        &[],
        storybook(json!({"build": "git --version"})),
    );
    write(&s, "src/components/Button.tsx", BUTTON);
    let message = refusal(check(&s), "storybook/missing-story");
    assert!(message.contains("src/components/Button.tsx"), "{message}");
    assert!(
        message.contains("src/components/Button.stories.tsx"),
        "{message}"
    );
}

#[test]
fn a_story_next_to_the_changed_component_passes_and_the_build_runs() {
    let s = scenario(
        "storybook-present",
        &[],
        storybook(json!({"build": "git --version", "test": "git --version"})),
    );
    write(&s, "src/components/Button.tsx", BUTTON);
    write(&s, "src/components/Button.stories.tsx", STORY);
    let (verdict, ids) = ran(&s);
    assert_eq!(verdict, Verdict::Pass);
    assert!(ids.contains(&"storybook-build".to_owned()), "{ids:?}");
    assert!(ids.contains(&"storybook-test".to_owned()), "{ids:?}");
}

#[test]
fn a_story_in_another_folder_or_with_another_name_does_not_count() {
    let s = scenario(
        "storybook-elsewhere",
        &[],
        storybook(json!({"build": "git --version"})),
    );
    write(&s, "src/components/Button.tsx", BUTTON);
    write(&s, "src/stories/Button.stories.tsx", STORY);
    write(&s, "src/components/Card.stories.tsx", STORY);
    refusal(check(&s), "storybook/missing-story");
}

#[test]
fn a_deleted_component_and_an_excluded_file_need_no_story() {
    let s = scenario(
        "storybook-deleted",
        &[("src/components/Old.tsx", BUTTON)],
        storybook(json!({"build": "git --version"})),
    );
    std::fs::remove_file(s.top.join("src/components/Old.tsx")).unwrap();
    write(
        &s,
        "src/components/index.tsx",
        "export * from './Button';\n",
    );
    assert_eq!(check(&s), Verdict::Pass);
}

#[test]
fn a_change_that_touches_no_story_runs_no_story_command() {
    // The build command would fail, so a run of it would refuse.
    let s = scenario(
        "storybook-untouched",
        &[],
        storybook(json!({"build": "git storybook-build-that-fails"})),
    );
    write(&s, "README.md", "Notes.\n");
    let (verdict, ids) = ran(&s);
    assert_eq!(verdict, Verdict::Pass);
    assert!(
        !ids.iter().any(|id| id.starts_with("storybook-")),
        "{ids:?}"
    );
    write(&s, "src/components/Button.tsx", BUTTON);
    write(&s, "src/components/Button.stories.tsx", STORY);
    refusal(check(&s), "storybook/build");
}

#[test]
fn a_repository_without_the_pack_is_unaffected() {
    for (label, packs) in [
        ("storybook-no-packs", None),
        (
            "storybook-recommended",
            Some(json!({"use": adlc_packs::rule_packs::recommended().unwrap()})),
        ),
    ] {
        let s = scenario(label, &[], packs);
        write(&s, "src/components/Button.tsx", BUTTON);
        write(&s, ".storybook/main.ts", "export default {};\n");
        let (verdict, ids) = ran(&s);
        assert_eq!(verdict, Verdict::Pass, "{label}");
        assert!(
            !ids.iter().any(|id| id.starts_with("storybook-")),
            "{label}: {ids:?}"
        );
    }
}

#[test]
fn pack_settings_only_on_the_branch_never_apply() {
    let s = scenario("storybook-branch", &[], None);
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(s.top.join(".adlc/config.json")).unwrap()).unwrap();
    config["packs"] = storybook(json!({"build": "git --version"})).unwrap();
    write(&s, "src/components/Button.tsx", BUTTON);
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    support::commit(&s.top);
    let (verdict, ids) = ran(&s);
    assert_eq!(verdict, Verdict::Pass);
    assert!(
        !ids.iter().any(|id| id.starts_with("storybook-")),
        "{ids:?}"
    );
}

#[cfg(unix)]
mod builds {
    use super::*;

    /// A synthetic story build: it fails and names the file when a story holds `BROKEN`.
    const BUILD: &str = "if grep -l BROKEN src/components/*.stories.tsx; then echo 'story does not build' >&2; exit 1; fi\n";
    /// A synthetic story test run: it fails when a story holds `FAILS`.
    const TEST: &str = "if grep -l FAILS src/components/*.stories.tsx; then echo 'story test failed' >&2; exit 1; fi\n";

    fn base(label: &str) -> Scenario {
        scenario(
            label,
            &[
                ("stories-build.sh", BUILD),
                ("stories-test.sh", TEST),
                ("src/components/Button.tsx", BUTTON),
                ("src/components/Button.stories.tsx", STORY),
            ],
            storybook(json!({"build": "sh stories-build.sh", "test": "sh stories-test.sh"})),
        )
    }

    #[test]
    fn a_broken_story_fails_static_checks_and_the_fix_passes() {
        let s = base("storybook-broken");
        write(&s, "src/components/Button.stories.tsx", BROKEN);
        let message = refusal(check(&s), "Static check `storybook/build`");
        assert!(message.contains("story does not build"), "{message}");
        write(
            &s,
            "src/components/Button.stories.tsx",
            &format!("{STORY}// Fixed.\n"),
        );
        assert_eq!(check(&s), Verdict::Pass);
    }

    #[test]
    fn a_failing_story_test_fails_static_checks() {
        let s = base("storybook-test-fails");
        write(
            &s,
            "src/components/Button.stories.tsx",
            &format!("{STORY}// FAILS\n"),
        );
        let message = refusal(check(&s), "Static check `storybook/test`");
        assert!(message.contains("story test failed"), "{message}");
    }

    #[test]
    fn a_change_to_a_component_alone_still_builds_its_stories() {
        let s = base("storybook-component");
        write(&s, "src/components/Button.stories.tsx", BROKEN);
        support::commit(&s.top);
        adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
        write(
            &s,
            "src/components/Button.tsx",
            &format!("{BUTTON}// Changed.\n"),
        );
        refusal(check(&s), "Static check `storybook/build`");
    }
}
