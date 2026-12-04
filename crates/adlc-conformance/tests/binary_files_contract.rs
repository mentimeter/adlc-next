use adlc_conformance::vectors;
use std::fs;

/// The text between two headings of the contract, with each run of white space as one space.
fn section(contract: &str, heading: &str, next: &str) -> String {
    let from = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract has {heading}"));
    let to = from
        + contract[from..]
            .find(next)
            .unwrap_or_else(|| panic!("{next} follows {heading}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn contract_states_how_signal_rules_read_binary_files() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### Binary files",
        "#### Run fields during planning",
    );
    for text in [
        "A file is binary when one side holds a NUL byte or bytes that are not UTF-8.",
        "The content decides, not a git attribute.",
        "A binary file has text when it is UTF-8, or when its path has a code file type",
        "each byte that is not UTF-8 becomes the Unicode replacement character.",
        "the diff rules of `outside-dependency`, `removal` and `lint-ignore`, the line count of `wide-change`, and the removal check on test files.",
        "A binary file that is not code also has text when it is not mostly unreadable.",
        "So one bad byte in a shell script, a make file or a YAML file hides no line.",
        "Lines are **mostly unreadable** when a NUL byte is in their first 8000 bytes, or when more than half of the lines that are not empty hold a NUL byte or bytes that are not UTF-8.",
        "`one_byte_that_is_not_utf8_does_not_hide_the_text_of_a_text_file`",
        "These rules skip a binary file without text, such as an image.",
        "The target of a symbolic link is not text.",
    ] {
        assert!(rule.contains(text), "§5 Binary files must say {text}");
    }

    let ids: Vec<String> = vectors::load("signals/rules.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "signals.lint-ignore.binary-code-file",
        "signals.outside.diff-binary-code-file",
        "signals.removal.diff-binary-removed-name",
        "signals.removal.diff-deleted-binary-code-file",
        "signals.wide.lines-over-binary-with-text",
        "signals.wide.binary-without-text",
        "signals.bc.binary-asset",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}

#[test]
fn contract_states_how_review_shows_binary_files() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### Review: binary files",
        "#### Review: the `tests` reviewer",
    );
    for text in [
        "The packet diff reads every file as text.",
        "It ignores git attributes: the `.gitattributes` files of the working tree and of the index, and the clone's `info/attributes` file.",
        "So an attribute never replaces a diff with `Binary files differ`",
        "A changed line is unreadable when it holds a NUL byte or bytes that are not UTF-8.",
        "| A code file | Added lines | Review refuses. The next action is to write the file as UTF-8 text without NUL bytes. |",
        "| A code file | Removed lines only | The diff. Each byte that is not UTF-8 shows as the Unicode replacement character. |",
        "| Any other file | Some changed lines | The diff. Each byte that is not UTF-8 and each NUL byte shows as the Unicode replacement character. |",
        "| Any other file | Mostly unreadable changed lines | A stub that names the file and the size of the diff. |",
        "Changed lines are mostly unreadable by the rule of §5, \"Binary files\": a NUL byte in their first 8000 bytes, or more than half of them unreadable.",
        "So one bad byte in a shell script, a make file or a container build file hides no other line from a reviewer.",
        "A code file is a path that a built-in pack's `files` globs match, or a path with a code file type",
        "A file whose diff shows no hunk has line 1 as its anchor.",
        "Such a file is a binary stub, a generated-file stub, a mode-only change or an empty file.",
    ] {
        assert!(
            rule.contains(text),
            "§6 Review: binary files must say {text}"
        );
    }
}
