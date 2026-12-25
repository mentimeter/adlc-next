pub(super) struct State<'a> {
    pub(super) label: &'a str,
    pub(super) test: Option<&'a str>,
    /// The reason of a `Cannot happen:` line.
    pub(super) reason: Option<&'a str>,
}

fn plain(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains('`')
}

fn unquote_path(test: &str) -> Option<&str> {
    test.strip_prefix('`')?.strip_suffix('`')
}

pub(super) fn test_path(line: &str) -> Option<&str> {
    unquote_path(line.trim_end().rsplit_once(". Test: ")?.1)
}

pub(super) fn state(line: &str) -> Option<State<'_>> {
    let (label, remainder) = line.trim_end().strip_prefix("- ")?.split_once(':')?;
    let (dependency, state) = label
        .split_once(" — ")
        .or_else(|| label.split_once(" - "))?;
    if !plain(dependency) || !plain(state) {
        return None;
    }
    if let Some((behavior, test)) = remainder.rsplit_once(". Test: ") {
        let path = unquote_path(test)?;
        return (plain(behavior)
            && path.trim() == path
            && !path.chars().any(char::is_control)
            && !path.contains(['`', '\\', ':'])
            && path.split('/').all(|part| !matches!(part, "" | "." | "..")))
        .then_some(State {
            label,
            test: Some(path),
            reason: None,
        });
    }
    let (behavior, reason) = remainder.rsplit_once(". Cannot happen: ")?;
    (plain(behavior) && plain(reason)).then_some(State {
        label,
        test: None,
        reason: Some(reason),
    })
}

pub(super) fn uncovered(section: &str, test_changed: impl Fn(&str) -> bool) -> Vec<&str> {
    section
        .lines()
        .filter_map(state)
        .filter_map(|state| (!test_changed(state.test?)).then_some(state.label))
        .collect()
}
