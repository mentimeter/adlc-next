use adlc_ticket::program::words;

#[test]
fn quoted_argument_is_one_word() {
    let got = words(r#"node --test --test-name-pattern="invalid input" x.test.mjs"#).unwrap();
    assert_eq!(
        got.iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>(),
        [
            "node",
            "--test",
            "--test-name-pattern=invalid input",
            "x.test.mjs"
        ]
    );
}

#[test]
fn quotes_join_and_empty_words_survive() {
    let got = words(r#"'it''s' "" FOO='a b' node"#).unwrap();
    assert_eq!(
        got.iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>(),
        ["its", "", "FOO=a b", "node"]
    );
    assert!(!got[0].assignment_ok);
    assert!(!got[1].assignment_ok);
    assert!(got[2].assignment_ok);
    assert!(!got[3].assignment_ok);
}

#[test]
fn shell_syntax_is_refused_and_named() {
    for (command, named) in [
        ("a | b", "'|'"),
        ("a > f", "'>'"),
        ("a; b", "';'"),
        ("a && b", "'&'"),
        ("$(x)", "'$'"),
        ("`x`", "'`'"),
        (r#""$HOME""#, "'$'"),
        (r#""a\"b""#, r"'\\'"),
        (r"a\ b", r"'\\'"),
        ("'open", "unclosed ' quote"),
        ("\"open", "unclosed \" quote"),
    ] {
        let error = words(command).unwrap_err();
        assert!(error.contains(named), "{command}: {error}");
        assert!(error.contains("no command was run"), "{error}");
    }
}

#[test]
fn quoted_shell_characters_are_literal_but_line_breaks_are_refused() {
    let got = words("check '--grep=a|b' \"*;<>(&)~?\" '$`\\' [abc]").unwrap();
    assert_eq!(
        got.iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>(),
        ["check", "--grep=a|b", "*;<>(&)~?", "$`\\", "[abc]"]
    );
    for command in ["check 'a\nb'", "check \"a\rb\"", "check\narg", "check\rarg"] {
        assert!(words(command).is_err(), "{command:?}");
    }
}

#[test]
fn assignments_and_file_placeholders_keep_quote_provenance() {
    let got = words(r#"FOO='a b' 'FOO'=bar FOO"="bar ""FOO=bar 1FOO=bar _A2=x {files} "{files}" {fi""les} {files}''"#).unwrap();
    assert!(got[0].assignment_ok);
    for word in &got[1..5] {
        assert!(!word.assignment_ok, "{word:?}");
    }
    assert!(got[5].assignment_ok);
    assert!(got[6].unquoted);
    for word in &got[7..] {
        assert!(!word.unquoted, "{word:?}");
    }
}

#[test]
fn only_spaces_and_tabs_split_and_leading_comments_are_refused() {
    let got = words("  check\targ\u{2003}value  ").unwrap();
    assert_eq!(
        got.iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>(),
        ["check", "arg\u{2003}value"]
    );
    for command in ["# comment", "check # comment", "FOO=bar # comment"] {
        assert!(words(command).unwrap_err().contains('#'), "{command}");
    }
    assert_eq!(words("check '#literal' a#b").unwrap()[1].text, "#literal");
}

#[test]
fn empty_program_word_is_refused_without_skipping_to_the_next_word() {
    let lookup = adlc_ticket::program::Lookup {
        top: std::path::Path::new("."),
        path: None,
        pathext: None,
    };
    for command in [r#""" node"#, "A=1 '' node"] {
        assert_eq!(
            lookup.find(command).unwrap_err(),
            "The check has no program. Add a program after any NAME=value words.",
            "{command}"
        );
    }
}
