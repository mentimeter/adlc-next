//! Quoting of one word for a POSIX shell.

/// `text` as one single-quoted shell word. The shell reads it back as the same text.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[test]
    fn quotes_every_word_and_escapes_single_quotes() {
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("plain"), "'plain'");
        assert_eq!(shell_quote("two words"), "'two words'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("$(x) `y` \"z\" \\"), "'$(x) `y` \"z\" \\'");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_reads_the_quoted_word_back_unchanged() {
        for text in [
            "",
            "plain",
            "it's",
            "a'b'c",
            "$HOME `id` \"q\" \\ *",
            "line\nbreak",
        ] {
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", shell_quote(text)))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(output.stdout).unwrap(), text);
        }
    }
}
