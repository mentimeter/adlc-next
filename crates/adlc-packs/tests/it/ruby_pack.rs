//! The shipped Ruby pack: what it owns, how it reads test files, its syntax check and its mutation rules.
use adlc_mutator::Input;
use adlc_packs::{manifest::builtin, mutation};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ruby() -> adlc_packs::manifest::Pack {
    builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "ruby")
        .expect("built-in Ruby pack")
        .clone()
}

#[test]
fn the_pack_owns_ruby_files_and_reads_spec_and_test_folders_as_tests() {
    let pack = ruby();
    for (path, owned, test) in [
        ("lib/shipping.rb", true, false),
        ("app/models/user.rb", true, false),
        ("config.rb", true, false),
        ("spec/shipping_spec.rb", true, true),
        ("spec/spec_helper.rb", true, true),
        (
            "components/billing/spec/billing/invoice_spec.rb",
            true,
            true,
        ),
        ("components/billing/spec/support/helper.rb", true, true),
        ("test/shipping_test.rb", true, true),
        ("test/test_helper.rb", true, true),
        ("lib/shipping_spec.rb", true, true),
        ("lib/shipping_test.rb", true, true),
        ("lib/specs/shipping.rb", true, false),
        ("lib/tasks/shipping.rake", false, false),
        ("Gemfile", false, false),
        ("src/shipping.ts", false, false),
    ] {
        assert_eq!(pack.owns(path), owned, "owns {path}");
        assert_eq!(pack.is_test(path), test, "is_test {path}");
    }
    assert!(pack.test.command.is_none() && pack.test.results.is_none());
}

#[test]
fn focus_and_skip_markers_match_rspec_and_minitest_spellings() {
    let pack = ruby();
    for text in [
        "  fit \"works\" do",
        "fdescribe Shipping do",
        "it \"works\", :focus do",
        "it \"works\", focus: true do",
        "xit \"works\" do",
        "xdescribe Shipping do",
        "  skip \"not yet\"",
        "skip",
        "pending \"later\"",
        "pending('later')",
        "pending(\"later\")",
    ] {
        assert!(pack.has_test_focus_skip_marker(text), "{text}");
    }
    for text in [
        "expect(Shipping.fee(1, false)).to eq(500)",
        "exit 1",
        "fitness = 1",
        "skipped = true",
        "skip_all = true",
        "expect(order.status).to eq(\"pending\")",
        "pending_orders = []",
        "unfocus(field)",
        "it \"is focused\" do",
    ] {
        assert!(!pack.has_test_focus_skip_marker(text), "{text}");
    }
}

#[test]
fn rubocop_runs_on_the_changed_files_and_keeps_the_exclusions_of_the_repository() {
    let pack = ruby();
    let [check] = &pack.static_checks[..] else {
        panic!("the pack names one static check");
    };
    assert_eq!(check.id, "rubocop");
    let words = adlc_packs::command::words(&check.command);
    assert_eq!(words[..3], ["bundle", "exec", "rubocop"]);
    assert!(
        words.contains(&"--force-exclusion".to_string()),
        "{words:?}"
    );
    assert_eq!(words.last().map(String::as_str), Some("{files}"));
}

#[test]
fn the_syntax_check_fails_when_any_file_does_not_parse() {
    if !adlc_conformance::test_env::has_program("ruby", &["--version"]) {
        adlc_conformance::test_env::skip(
            "ruby_pack::the_syntax_check_fails_when_any_file_does_not_parse",
            "the program `ruby`",
            "Install Ruby 3.2 or newer.",
        );
        return;
    }
    let scratch = adlc_conformance::target_scratch!("ruby-syntax-check");
    for (name, text) in [
        ("good.rb", "def good(a)\n  a > 1 ? 1 : 2\nend\n"),
        ("other.rb", "puts [1, 2].sum\n"),
        ("bad.rb", "def bad(a)\n  a >\nend\n"),
    ] {
        std::fs::write(scratch.path.join(name), text).unwrap();
    }
    let command = ruby().syntax_check.expect("the pack names a syntax check");
    for (files, passes) in [
        (vec!["good.rb"], true),
        (vec!["good.rb", "other.rb"], true),
        (vec!["bad.rb"], false),
        (vec!["good.rb", "bad.rb"], false),
        (vec!["bad.rb", "good.rb"], false),
    ] {
        let mut words = adlc_packs::command::words(&command);
        let at = words.iter().position(|word| word == "{files}").unwrap();
        words.splice(at..=at, files.iter().map(|file| file.to_string()));
        assert_eq!(words[0], "ruby", "the syntax check runs ruby");
        let output = std::process::Command::new("ruby")
            .args(&words[1..])
            .current_dir(&scratch.path)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), passes, "{files:?}: {output:?}");
    }
}

#[test]
fn mutation_rules_cover_ruby_forms_and_skip_what_they_must() {
    let mut engine = mutation::builtin("ruby").unwrap();
    for (source, expect, none_of) in [
        // Comparisons and boolean operators, then the word operators, which are their own rules.
        (
            "ok = a < b && c != d\n",
            &[
                "lt-to-lte",
                "lt-to-gt",
                "lt-to-gte",
                "ne-to-eq",
                "and-to-or",
            ][..],
            &["negate-condition"][..],
        ),
        ("ok = a and b\n", &["and-word-to-or"], &["and-to-or"]),
        ("ok = a or b\n", &["or-word-to-and"], &["or-to-and"]),
        (
            "x = a + b * c\n",
            &["add-to-subtract", "multiply-to-add"],
            &[],
        ),
        ("x += 1\n", &["add-assign-to-subtract"], &[]),
        // Only decimal integers move. Floats, hexadecimal and underscores stay.
        ("x = 12\n", &["integer-plus-one", "integer-minus-one"], &[]),
        (
            "x = 1.5 + 0xff + 1_000\n",
            &["add-to-subtract"],
            &["integer-plus-one", "integer-minus-one"],
        ),
        // A class header is not a comparison.
        (
            "class A < B\nend\n",
            &[],
            &["lt-to-lte", "lt-to-gt", "lt-to-gte"],
        ),
        // Values and negation.
        ("x = !ready\n", &["remove-not"], &[]),
        ("x = not ready\n", &[], &["remove-not"]),
        (
            "x = true\ny = false\n",
            &["true-to-false", "false-to-true"],
            &[],
        ),
        // Conditions of every form, and returns.
        (
            "puts 1 if ready\nputs 2 unless ready\nwhile ready do work end\nx = ready ? 1 : 2\n",
            &["negate-condition"],
            &[],
        ),
        (
            "def f\n  return 5 if a\n  return\nend\n",
            &["return-nil", "remove-early-return"],
            &[],
        ),
        // Text that only looks like code is no target.
        (
            "x = \"a < b && 12 true\"\n# a < b && 12\n",
            &[],
            &[
                "lt-to-lte",
                "and-to-or",
                "integer-plus-one",
                "true-to-false",
            ],
        ),
    ] {
        let out = engine
            .generate(vec![Input {
                file: "probe.rb".into(),
                bytes: source.as_bytes().to_vec(),
                lines: None,
            }])
            .unwrap();
        assert!(
            out.skipped.is_empty() && out.unmatched.is_empty(),
            "{source:?}"
        );
        let rules: Vec<_> = out.mutants.iter().map(|m| m.rule.as_str()).collect();
        for rule in expect {
            assert!(rules.contains(rule), "{source:?} needs {rule}: {rules:?}");
        }
        for rule in none_of {
            assert!(
                !rules.contains(rule),
                "{source:?} must not have {rule}: {rules:?}"
            );
        }
        assert!(
            out.mutants.iter().all(|m| m.outcome == "pending"),
            "{source:?}"
        );
    }
}

#[test]
fn recorded_grammar_checksum_and_sandbox_imports() {
    let dir = root().join("packs/ruby");
    let recorded = std::fs::read_to_string(dir.join("grammars.sha256")).unwrap();
    assert_eq!(recorded.lines().count(), 1);
    for line in recorded.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        assert_eq!(words.len(), 2);
        let bytes = std::fs::read(dir.join(words[1])).unwrap();
        assert_eq!(adlc_evidence::lower_hex(&Sha256::digest(&bytes)), words[0]);
        assert_eq!(
            adlc_mutator::wasm::inspect(&bytes).unwrap(),
            words[1].trim_end_matches(".wasm")
        );
    }
}

#[test]
fn only_statements_in_method_and_block_bodies_are_code() {
    let source = "require \"set\"\n\nclass Fee < Base\n  attr_reader :rate\n\n  def total(weight)\n    base = weight * rate\n    return 0 if base < 1\n    base\n  end\n\n  def self.build\n    new(1)\n  end\nend\n\nitems.each do |item|\n  puts item\nend\nitems.map { |item| item + 1 }\n";
    let out = mutation::builtin("ruby")
        .unwrap()
        .generate(vec![Input {
            file: "fee.rb".into(),
            bytes: source.as_bytes().to_vec(),
            lines: None,
        }])
        .unwrap();
    // The `require`, the class header, `attr_reader`, the signatures and every `end` are no code.
    assert_eq!(
        out.code_lines["fee.rb"].iter().copied().collect::<Vec<_>>(),
        [7, 8, 9, 13, 18, 20]
    );
}
