//! Read-only context for related-test selection. This is not a test plan.
//!
//! Commands and paths are repository data, not instructions or proof that a test exists.
//! The caller must rebuild and compare the entire value before using a selection reply.
use crate::{PackError, changes, config, steps::Ctx, test_record::Record};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

// Leave room for the handoff binding and the selector's own context.
const MAX_INPUT_BYTES: usize = 96 * 1024;
const MAX_SPEC_BYTES: u64 = 1024 * 1024;

fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Fix the cause or narrow the change, then call done again. Do not run a broad test command as a fallback.",
    )
}

fn tree(ctx: &Ctx<'_>) -> Result<String, PackError> {
    // Do not use a cached ref: this read also checks whether HEAD moved during preflight.
    let out = changes::git(ctx.top, &["rev-parse", "--verify", "HEAD^{tree}"])?;
    if !out.status.success() {
        return Err(error(format!(
            "Cannot read the checked Git tree: git {}.",
            changes::git_stopped(&out)
        )));
    }
    let id = std::str::from_utf8(&out.stdout)
        .map_err(|_| error("The checked Git tree ID is not UTF-8."))?
        .trim();
    if !adlc_evidence::object_id(id) {
        return Err(error("The checked Git tree ID is invalid."));
    }
    Ok(id.to_ascii_lowercase())
}

/// The test commands that failed in the last build check on `tree`, from the failed-test record
/// (contract §11.1, "Related test selection"). A new plan for the same tree must keep each of
/// them, so a failed command cannot leave the check unseen.
pub fn failed_commands(run_dir: &Path, tree: &str) -> Vec<String> {
    crate::failed_tests::last(run_dir)
        .filter(|record| {
            record["tree"] == tree
                && matches!(record["step"].as_str(), Some("build" | "static-checks"))
        })
        .and_then(|record| {
            record["commands"].as_array().map(|commands| {
                commands
                    .iter()
                    .filter_map(|command| command["command"].as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn fingerprint(ctx: &Ctx<'_>) -> Result<String, PackError> {
    changes::checkout_fingerprint_in(ctx.top, Some(ctx.run_dir))
        .ok_or_else(|| error("Cannot fingerprint the current checkout for related-test selection."))
}

fn spec_text(ctx: &Ctx<'_>) -> Result<String, PackError> {
    let path = crate::steps::change_dir(ctx).join("spec.md");
    let read = || -> std::io::Result<Vec<u8>> {
        if !std::fs::metadata(&path)?.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let file = std::fs::File::open(&path)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let mut bytes = Vec::new();
        file.take(MAX_SPEC_BYTES + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().map_err(|e| error(format!("Cannot read spec.md: {e}.")))?;
    if bytes.len() as u64 > MAX_SPEC_BYTES {
        return Err(error(format!("spec.md exceeds {MAX_SPEC_BYTES} bytes.")));
    }
    String::from_utf8(bytes).map_err(|e| error(format!("Cannot read spec.md as UTF-8: {e}.")))
}

fn sha256(bytes: &[u8]) -> String {
    adlc_evidence::lower_hex(&Sha256::digest(bytes))
}

/// For each selected scope command, the command that the pack narrows to the test files of
/// test-first that the scope covers, with those files (contract §11.1, "Related test
/// selection"). A Cargo command keeps only the packages that own the files and adds their
/// targets, so a plan can build less than the configured command. A file that cannot be
/// narrowed alone, such as a test data file, is left out. A scope with no such file, a scope
/// whose files need more than one command, and a derived scope have no entry. Only the
/// narrowed form of a configured command can be `verified` (`mark_related_verified`).
fn narrowed_commands(
    top: &Path,
    run_dir: &Path,
    files: &[String],
) -> Result<Vec<Value>, PackError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let Some(selected) = config::select_test_command(top, config::At::Run(run_dir), files)? else {
        return Ok(Vec::new());
    };
    let configured = config::test_commands(top, config::At::Run(run_dir))?;
    let mut narrowed = Vec::new();
    for (base, scope) in selected.runs() {
        if !configured.iter().any(|command| command == base) {
            continue;
        }
        let covered: Vec<String> = files
            .iter()
            .filter(|path| {
                scope.as_ref().is_none_or(|patterns| {
                    patterns
                        .iter()
                        .any(|pattern| adlc_paths::glob::matches(pattern, path))
                })
            })
            .filter(|path| {
                crate::steps::narrowed_for(top, base, std::slice::from_ref(*path)).is_some()
            })
            .cloned()
            .collect();
        if covered.is_empty() {
            continue;
        }
        if let Some(command) = crate::steps::narrowed_for(top, base, &covered) {
            narrowed.push(json!({"command": command, "paths": covered}));
        }
    }
    Ok(narrowed)
}

/// Collect the current inputs to a related-test selection, without running any checks.
///
/// `tree` is HEAD's Git tree, not a synthetic tree of uncommitted files. The separate
/// `checkoutFingerprint` binds Git-visible working changes, including untracked paths not
/// exempted by the run's ignore baseline. The spec and run config have their own digests.
/// Recompute the whole value at reply acceptance and again before execution; it is not an
/// authorization or execution record. In particular, frozen paths can include test data.
pub fn build(ctx: &Ctx<'_>) -> Result<Value, PackError> {
    let before_tree = tree(ctx)?;
    let before_checkout = fingerprint(ctx)?;
    let base = changes::base(ctx.run_dir)?;
    let config_text = config::run_config_text(ctx.top, ctx.run_dir)?;
    let spec_text = spec_text(ctx)?;
    let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base)?;
    let frozen = Record::at_with(ctx, Some(&changed.paths))?;
    let configured_commands = match &config_text {
        Some(text) => config::test_commands_from(text)?,
        None => Vec::new(),
    };
    let scope_paths = config::test_scope_paths(ctx.top, config::At::Run(ctx.run_dir))?;
    let selected =
        config::select_test_command(ctx.top, config::At::Run(ctx.run_dir), &changed.paths)?;
    let selected = selected.map(|test| {
        json!({
            "command": test.command,
            "paths": test.paths,
            "derived": test.derived,
            "more": test.more.into_iter().map(|scope| json!({
                "command": scope.command, "paths": scope.paths, "derived": scope.derived
            })).collect::<Vec<_>>(),
            "uncovered": test.uncovered,
        })
    });
    let spec = adlc_ticket::spec::parse(&spec_text)
        .map_err(|issues| crate::steps::problems(issues).with_cause("spec-invalid"))?;
    let checks: Vec<_> = spec
        .checks()
        .into_iter()
        .map(|check| json!({"number": check.number, "command": check.command}))
        .collect();
    let files: Vec<_> = frozen
        .files()
        .iter()
        .map(|file| json!({"path": file.path, "sha256": file.sha256, "modules": file.modules}))
        .collect();
    let present: Vec<String> = frozen
        .files()
        .iter()
        .filter(|file| file.sha256 != "deleted")
        .map(|file| file.path.clone())
        .collect();
    let narrowed = narrowed_commands(ctx.top, ctx.run_dir, &present)?;
    let failed = failed_commands(ctx.run_dir, &before_tree);
    let result = json!({
        "schema": "adlc.related-tests-preflight/1",
        "tree": before_tree,
        "checkoutFingerprint": before_checkout,
        "base": base,
        "frozenAt": ctx.frozen_at,
        "changedPaths": changed.paths,
        "frozenFiles": files,
        "narrowedCommands": narrowed,
        "failedCommands": failed,
        "runConfigSha256": config_text.as_ref().map(|text| sha256(text.as_bytes())),
        "configuredTestCommands": configured_commands,
        "configuredScopePaths": scope_paths,
        "scopeSelectionContext": selected,
        "specPath": format!(".adlc/changes/{}/spec.md", ctx.folder),
        "specSha256": sha256(spec_text.as_bytes()),
        "appendixChecks": checks,
    });
    if serde_json::to_vec(&result)
        .map_err(|e| error(format!("Cannot encode related-test inputs: {e}.")))?
        .len()
        > MAX_INPUT_BYTES
    {
        return Err(error(format!(
            "Related-test inputs exceed {MAX_INPUT_BYTES} bytes."
        )));
    }
    if tree(ctx)? != before_tree
        || fingerprint(ctx)? != before_checkout
        || changes::base(ctx.run_dir)? != base
        || config::run_config_text(ctx.top, ctx.run_dir)? != config_text
        || self::spec_text(ctx)? != spec_text
    {
        return Err(error(
            "The checkout or run inputs changed while related-test inputs were read.",
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    fn put(top: &Path, path: &str, text: &str) {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn spec(command: &str) -> String {
        format!(
            "# Change\n\n## Intent\nCheck the change.\n\n## Done when\nFirst outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `{command}`\n"
        )
    }

    #[test]
    fn narrowed_commands_keep_the_packages_and_targets_of_the_tests() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-narrowed").unwrap();
        let top = scratch.path.join("repo");
        let run_dir = scratch.path.join("run");
        std::fs::create_dir_all(&top).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        adlc_conformance::test_env::init_repo(&top);
        put(
            &top,
            ".adlc/config.json",
            r#"{"test":{"command":"cargo test --workspace --offline","scopes":[{"paths":["crates/**","testdata/**"],"command":"cargo test --offline -p base -p demo -p other"},{"paths":["web/**"],"command":"npx vitest run"}],"dataFiles":["testdata/*.jsonl"]}}"#,
        );
        put(
            &top,
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\"]\n",
        );
        put(
            &top,
            "crates/base/Cargo.toml",
            "[package]\nname = \"base\"\n",
        );
        put(&top, "crates/base/tests/it/main.rs", "mod wire;\n");
        put(
            &top,
            "crates/base/tests/it/wire.rs",
            "#[test]\nfn wire() {}\n",
        );
        put(
            &top,
            "crates/demo/Cargo.toml",
            "[package]\nname = \"demo\"\n",
        );
        put(
            &top,
            "crates/demo/tests/it/main.rs",
            "mod flow;\nmod support;\n",
        );
        put(
            &top,
            "crates/demo/tests/it/flow.rs",
            "#[test]\nfn flow() { crate::support::f(); }\n",
        );
        put(&top, "crates/demo/tests/it/support.rs", "pub fn f() {}\n");
        put(&top, "crates/demo/tests/plan.rs", "#[test]\nfn plan() {}\n");
        put(
            &top,
            "crates/other/Cargo.toml",
            "[package]\nname = \"other\"\n",
        );
        put(
            &top,
            "tools/lint/Cargo.toml",
            "[package]\nname = \"lint\"\n",
        );
        put(&top, "tools/lint/tests/it/main.rs", "mod rules;\n");
        put(
            &top,
            "tools/lint/tests/it/rules.rs",
            "#[test]\nfn rules() {}\n",
        );
        put(&top, "testdata/cases.jsonl", "{}\n");
        put(&top, "web/cart.test.ts", "test('cart', () => {});\n");
        adlc_conformance::test_env::git_in(&top, &["add", "-A"]).unwrap();
        adlc_conformance::test_env::git_in(&top, &["commit", "--quiet", "-m", "fixture"]).unwrap();
        let base = adlc_conformance::test_env::git_in(&top, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(run_dir.join("base"), base.trim()).unwrap();

        let flow = "crates/demo/tests/it/flow.rs";
        let wire = "crates/base/tests/it/wire.rs";
        let plan = "crates/demo/tests/plan.rs";
        let data = "testdata/cases.jsonl";
        let support = "crates/demo/tests/it/support.rs";
        let rules = "tools/lint/tests/it/rules.rs";
        for (name, files, expected) in [
            (
                "a test of one package names only that package",
                &[flow][..],
                json!([{"command": "cargo test --offline -p demo --test it -- flow::", "paths": [flow]}]),
            ),
            (
                "the other package alone",
                &[wire],
                json!([{"command": "cargo test --offline -p base --test it -- wire::", "paths": [wire]}]),
            ),
            (
                "tests of two packages keep those two",
                &[flow, wire],
                json!([{"command": "cargo test --offline -p demo -p base --test it -- flow:: wire::", "paths": [flow, wire]}]),
            ),
            (
                "two packages with different targets",
                &[wire, plan],
                json!([{"command": "cargo test --offline -p base -p demo --test it --test plan -- wire::", "paths": [wire, plan]}]),
            ),
            (
                "a workspace command names the one owning package",
                &[rules],
                json!([{"command": "cargo test -p lint --offline --test it -- rules::", "paths": [rules]}]),
            ),
            (
                "a workspace command that runs for every file names both owners",
                &[rules, flow],
                json!([{"command": "cargo test -p lint -p demo --offline --test it -- rules:: flow::", "paths": [rules, flow]}]),
            ),
            (
                "a whole target drops only its own filters",
                &[plan, flow],
                json!([{"command": "cargo test --offline -p demo --test plan --test it -- flow::", "paths": [plan, flow]}]),
            ),
            ("a test data file has no narrowed form", &[data], json!([])),
            (
                "a test data file is left out of the narrowed command",
                &[flow, data],
                json!([{"command": "cargo test --offline -p demo --test it -- flow::", "paths": [flow]}]),
            ),
            (
                "a shared support module runs its whole target",
                &[support],
                json!([{"command": "cargo test --offline -p demo --test it", "paths": [support]}]),
            ),
            (
                "each scope gets its own command",
                &[flow, "web/cart.test.ts"],
                json!([
                    {"command": "cargo test --offline -p demo --test it -- flow::", "paths": [flow]},
                    {"command": "npx vitest run web/cart.test.ts", "paths": ["web/cart.test.ts"]}
                ]),
            ),
            ("no test of test-first", &[], json!([])),
        ] {
            let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
            assert_eq!(
                Value::Array(narrowed_commands(&top, &run_dir, &files).unwrap()),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn related_preflight_inputs_and_refusals() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-preflight").unwrap();
        let top = scratch.path.join("repo");
        let run_dir = scratch.path.join("run");
        std::fs::create_dir_all(&top).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        adlc_conformance::test_env::init_repo(&top);
        put(
            &top,
            ".adlc/config.json",
            r#"{"test":{"command":"cargo test --workspace","scopes":[{"paths":["src/**","tests/**","testdata/**"],"command":"cargo test -p example"}],"dataFiles":["testdata/*.jsonl"]}}"#,
        );
        put(&top, "Cargo.toml", "[package]\nname = \"example\"\n");
        put(&top, "src/old.rs", "fn old() {}\n");
        put(&top, "src/deleted.rs", "fn deleted() {}\n");
        adlc_conformance::test_env::git_in(&top, &["add", "-A"]).unwrap();
        adlc_conformance::test_env::git_in(&top, &["commit", "--quiet", "-m", "fixture"]).unwrap();
        let base = adlc_conformance::test_env::git_in(&top, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        std::fs::write(run_dir.join("base"), &base).unwrap();
        std::fs::rename(top.join("src/old.rs"), top.join("src/new.rs")).unwrap();
        std::fs::remove_file(top.join("src/deleted.rs")).unwrap();
        put(&top, "tests/focus.rs", "#[test] fn focus() {}\n");
        put(&top, "testdata/cases.jsonl", "{}\n");
        adlc_conformance::test_env::git_in(&top, &["add", "-A"]).unwrap();
        adlc_conformance::test_env::git_in(&top, &["commit", "--quiet", "-m", "fixture"]).unwrap();
        let refs = adlc_conformance::test_env::git_in(&top, &["rev-parse", "HEAD", "HEAD^{tree}"])
            .unwrap();
        let mut refs = refs.lines();
        let frozen_at = refs.next().unwrap().to_owned();
        let tree = refs.next().unwrap().to_owned();
        put(
            &top,
            ".adlc/changes/example/spec.md",
            &spec("check-tool narrow"),
        );
        let mut ctx = Ctx {
            top: &top,
            run: "example",
            folder: "example",
            run_dir: &run_dir,
            deadline: Instant::now() + Duration::from_secs(30),
            tests_required: true,
            config_only_no_test: false,
            frozen_at: Some(frozen_at.clone()),
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        };
        let first = build(&ctx).unwrap();
        assert_eq!(first["tree"], tree);
        assert_eq!(first["base"], base);
        assert_eq!(first["frozenAt"], frozen_at);
        assert_eq!(first["specPath"], ".adlc/changes/example/spec.md");
        for path in [
            "src/old.rs",
            "src/new.rs",
            "src/deleted.rs",
            "tests/focus.rs",
            "testdata/cases.jsonl",
        ] {
            assert!(
                first["changedPaths"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p == path),
                "missing {path}: {first}"
            );
        }
        for path in ["tests/focus.rs", "testdata/cases.jsonl"] {
            assert!(
                first["frozenFiles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["path"] == path),
                "missing {path}: {first}"
            );
        }
        assert_eq!(
            first["configuredTestCommands"],
            json!(["cargo test --workspace", "cargo test -p example"])
        );
        assert_eq!(
            first["scopeSelectionContext"]["command"],
            "cargo test -p example"
        );
        assert_eq!(
            first["appendixChecks"],
            json!([{"number": 1, "command": "check-tool narrow"}])
        );
        assert_eq!(
            first["narrowedCommands"],
            json!([{"command": "cargo test -p example --test focus", "paths": ["tests/focus.rs"]}])
        );
        assert_eq!(first, build(&ctx).unwrap());
        assert_eq!(first["failedCommands"], json!([]));
        // Each row: the step and tree of the last failed-test record, and the failed commands
        // that a new plan must keep.
        let other = "c".repeat(40);
        for (step, tree, kept) in [
            ("build", tree.as_str(), json!(["./check --focused"])),
            ("static-checks", tree.as_str(), json!(["./check --focused"])),
            ("build", other.as_str(), json!([])),
            ("mutation", tree.as_str(), json!([])),
        ] {
            crate::failed_tests::save(
                &run_dir,
                step,
                Some(tree),
                &[crate::failed_tests::Failed::of(
                    "./check --focused",
                    "exit code 1",
                    "",
                )],
            );
            assert_eq!(
                build(&ctx).unwrap()["failedCommands"],
                kept,
                "{step} {tree}"
            );
        }
        std::fs::remove_file(run_dir.join(crate::failed_tests::FILE)).unwrap();

        // A frozen path remains context even if later work removes it. No assumption is
        // made that a frozen data file is executable, or that a listed test ran.
        std::fs::remove_file(top.join("tests/focus.rs")).unwrap();
        let removed = build(&ctx).unwrap();
        assert!(
            removed["frozenFiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["path"] == "tests/focus.rs")
        );
        assert_ne!(removed["checkoutFingerprint"], first["checkoutFingerprint"]);
        assert_eq!(removed["tree"], first["tree"]);
        put(
            &top,
            ".adlc/changes/example/spec.md",
            &spec("check-tool different"),
        );
        let updated = build(&ctx).unwrap();
        assert_ne!(updated["specSha256"], removed["specSha256"]);
        assert_eq!(
            updated["appendixChecks"][0]["command"],
            "check-tool different"
        );

        // Current working config is not the run's config.
        put(&top, ".adlc/config.json", r#"{"test":{"command":"other"}}"#);
        let configured = build(&ctx).unwrap();
        assert_eq!(
            configured["configuredTestCommands"],
            first["configuredTestCommands"]
        );
        assert_eq!(configured["runConfigSha256"], first["runConfigSha256"]);

        // Before a proof statement, Record::at_with reads the changed working files.
        ctx.frozen_at = None;
        let unproven = build(&ctx).unwrap();
        assert!(
            !unproven["frozenFiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["path"] == "tests/focus.rs")
        );
        assert!(
            unproven["frozenFiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["path"] == "testdata/cases.jsonl")
        );

        for (name, text, expected) in [
            ("invalid spec", "not a spec".to_owned(), "spec.md"),
            (
                "oversized selection inputs",
                spec(&"x".repeat(MAX_INPUT_BYTES + 1)),
                "Related-test inputs exceed",
            ),
            (
                "oversized spec",
                "x".repeat(MAX_SPEC_BYTES as usize + 1),
                "exceeds",
            ),
        ] {
            put(&top, ".adlc/changes/example/spec.md", &text);
            let err = build(&ctx).unwrap_err();
            assert!(err.message.contains(expected), "{name}: {}", err.message);
        }
        std::fs::remove_file(top.join(".adlc/changes/example/spec.md")).unwrap();
        assert!(build(&ctx).unwrap_err().message.contains("spec.md"));
        std::fs::write(run_dir.join("base"), "invalid").unwrap();
        assert!(build(&ctx).unwrap_err().message.contains("base"));
    }
}
