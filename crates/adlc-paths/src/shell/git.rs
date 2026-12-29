//! Git global options, nested repositories, `git rm` and `git restore` operands.

use super::*;

/// Strip only global options whose effects the path guard can account for.
/// Git applies each -C to the preceding directory; it does not change the
/// shell's directory or the base used for redirects and later commands.
pub(super) fn git_global_options(
    words: &[Word],
    before: &Directories,
    root: Option<&str>,
    validate_root: bool,
    separate: bool,
) -> Result<(Vec<Word>, Directories, bool), ReadError> {
    let mut folders = before.clone();
    let mut changed_folders = Vec::new();
    let mut ambiguous_folder = false;
    let mut i = 1;
    while let Some(word) = words.get(i) {
        let text = word
            .literal()
            .map_err(|why| ReadError::Unknown(format!("cannot read git global option: {why}")))?;
        if !text.starts_with('-') {
            break;
        }
        // `git --version` as the last word prints the version, as `git version` does.
        if text == "--version" && i + 1 == words.len() {
            break;
        }
        if matches!(text, "-P" | "--no-pager" | "--no-optional-locks") {
            i += 1;
            continue;
        }
        if text == "-c" {
            let setting = words.get(i + 1).filter(|value| !value.ansi_escape);
            match setting.map(Word::literal) {
                Some(Ok(setting)) if display_git_config(setting) => {
                    i += 2;
                    continue;
                }
                Some(Ok(setting)) => {
                    let key = setting.split_once('=').map_or(setting, |(key, _)| key);
                    return Err(ReadError::Unknown(format!(
                        "git -c `{key}` is not a display key such as `color.ui`; omit it"
                    )));
                }
                _ => {
                    return Err(ReadError::Unknown(
                        "git -c needs a literal display key such as `color.ui=never`".into(),
                    ));
                }
            }
        }
        let (dir, consumed) = if text == "-C" {
            let value = words
                .get(i + 1)
                .ok_or_else(|| ReadError::Unknown("git -C needs a literal folder".into()))?;
            if value.ansi_escape {
                return Err(ReadError::Unknown(
                    "git -C has an encoded folder; write it literally".into(),
                ));
            }
            (
                value.literal().map_err(|why| {
                    ReadError::Unknown(format!("cannot read git -C folder: {why}"))
                })?,
                2,
            )
        } else {
            return Err(ReadError::Unknown(format!(
                "unsupported git global option `{text}`; omit it"
            )));
        };
        // A leading separator without a drive is rooted on the current Windows
        // drive or share, not relative to the previous -C folder. A `\\?\C:\` folder
        // names one exact folder on a drive. Only the personal-settings scan reads it,
        // to prove a separate repository or to name its writes.
        let windows_root = root.is_some_and(|root| has_drive(root) || root.starts_with("\\\\"));
        let exact = windows_root && separate && crate::verbatim::is_verbatim_drive(dir);
        ambiguous_folder |= windows_root && dir.starts_with(['/', '\\']) && !exact;
        let mut next = Vec::new();
        for cwd in &folders {
            let folder = if exact {
                Some(dir.to_string())
            } else {
                join_folder(cwd, dir)
            };
            union(&mut next, &[folder]);
        }
        changed_folders.extend(next.iter().cloned());
        folders = next;
        i += consumed;
    }
    if validate_root && ambiguous_folder {
        return Err(ReadError::Directory(
            "git -C has a Windows-rooted folder; use a drive-qualified or relative path".into(),
        ));
    }
    // Reads have no known worktree writes. For known writers, validate every
    // -C transition, including directories subsequently replaced by an absolute -C.
    if validate_root
        && words
            .get(i)
            .is_some_and(|word| git_worktree_writer(&word.text))
        && let Some(root) = root
    {
        for cwd in &changed_folders {
            if separate && separate_repository(root, cwd.as_deref()) {
                continue;
            }
            let paths = crate::resolve::resolve(root, cwd.as_deref(), ".").map_err(|_| {
                ReadError::Directory("git -C folder is not known to be inside the worktree".into())
            })?;
            if paths.text.iter().chain(&paths.written).any(|path| {
                path.split('/')
                    .next()
                    .is_some_and(|part| part.eq_ignore_ascii_case(".git"))
            }) {
                return Err(ReadError::Directory(
                    "git -C cannot use the repository's .git folder".into(),
                ));
            }
            check_git_folder(root, cwd.as_deref())?;
        }
    }
    let mut parsed = vec![words[0].clone()];
    parsed.extend_from_slice(&words[i..]);
    Ok((parsed, folders, ambiguous_folder))
}

/// True when the folder is the top of a separate repository outside the worktree, and
/// git there can only write below that folder. The proof reads the repository without
/// running git and fails closed:
///
/// - the folder exists, and neither it nor the worktree contains the other;
/// - its `.git` is a real folder that git accepts as a repository, so git does not
///   search the parent folders;
/// - it is not a linked worktree, and its config sets only keys on a short list. So
///   `core.worktree`, includes, filters, hooks paths and `extensions.worktreeConfig`
///   are refused;
/// - its hooks folder holds only `*.sample` files.
///
/// Global and system config cannot move the worktree. They belong to the person.
pub(super) fn separate_repository(root: &str, cwd: Option<&str>) -> bool {
    use std::path::Path;
    let Ok(root) = Path::new(root).canonicalize() else {
        return false;
    };
    let Ok(dir) = root.join(cwd.unwrap_or(".")).canonicalize() else {
        return false;
    };
    if dir.starts_with(&root) || root.starts_with(&dir) {
        return false;
    }
    let git = dir.join(".git");
    let real_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !real_dir(&git) || !git.join("objects").is_dir() || !git.join("refs").is_dir() {
        return false;
    }
    for name in ["commondir", "gitdir", "config.worktree"] {
        if !matches!(std::fs::symlink_metadata(git.join(name)), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            return false;
        }
    }
    let head = std::fs::symlink_metadata(git.join("HEAD"))
        .is_ok_and(|meta| meta.is_file())
        .then(|| std::fs::read_to_string(git.join("HEAD")).ok())
        .flatten();
    if !head.is_some_and(|head| valid_head(head.trim_end())) {
        return false;
    }
    let config = git.join("config");
    if !std::fs::symlink_metadata(&config)
        .is_ok_and(|meta| meta.is_file() && meta.len() <= 64 * 1024)
    {
        return false;
    }
    if !std::fs::read_to_string(&config).is_ok_and(|text| plain_repository_config(&text)) {
        return false;
    }
    match std::fs::read_dir(git.join("hooks")) {
        Ok(entries) => entries.into_iter().all(|entry| {
            entry.is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".sample"))
            })
        }),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound && !git.join("hooks").exists(),
    }
}

pub(super) fn valid_head(head: &str) -> bool {
    head.strip_prefix("ref: refs/").is_some_and(|name| {
        !name.is_empty() && !name.contains("..") && name.bytes().all(|b| b > b' ' && b != 0x7f)
    }) || (matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// True when every line of a repository config is blank, a comment, a section header
/// or a key on the list below. These keys run no program and do not move the worktree.
pub(super) fn plain_repository_config(text: &str) -> bool {
    const KEYS: &[(&str, &[&str])] = &[
        (
            "core",
            &[
                "repositoryformatversion",
                "filemode",
                "bare",
                "logallrefupdates",
                "ignorecase",
                "precomposeunicode",
                "symlinks",
                "autocrlf",
                "eol",
                "safecrlf",
            ],
        ),
        ("remote", &["url", "pushurl", "fetch", "tagopt"]),
        ("branch", &["remote", "merge", "rebase"]),
        ("user", &["name", "email"]),
        ("commit", &["gpgsign"]),
        ("tag", &["gpgsign"]),
        ("extensions", &["objectformat"]),
        ("init", &["defaultbranch"]),
    ];
    let mut section: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        // A continued value could hide the next line from this reading.
        if line.ends_with('\\') {
            return false;
        }
        if let Some(header) = line.strip_prefix('[') {
            let Some(header) = header.strip_suffix(']') else {
                return false;
            };
            // Only `[name]` and `[name "subsection"]`; no dotted or nested forms.
            let (name, sub) = match header.split_once(' ') {
                Some((name, sub)) => (name, Some(sub)),
                None => (header, None),
            };
            let name = name.to_ascii_lowercase();
            let has_sub = matches!(name.as_str(), "remote" | "branch");
            let sub_ok = sub.is_some_and(|sub| {
                sub.len() >= 2
                    && sub.starts_with('"')
                    && sub.ends_with('"')
                    && !sub[1..sub.len() - 1].contains(['"', '\\'])
            });
            if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || has_sub != sub_ok
                || (!has_sub && sub.is_some())
            {
                return false;
            }
            section = Some(name);
            continue;
        }
        let key = line
            .split(['=', ' ', '\t'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let allowed = section.as_deref().is_some_and(|section| {
            KEYS.iter()
                .any(|(name, keys)| *name == section && keys.contains(&key.as_str()))
        });
        if !allowed {
            return false;
        }
    }
    true
}

// A nested repository can select a different worktree or executable config.
// Do not run git there based on path checks for the enclosing repository.
pub(super) fn check_git_folder(root: &str, cwd: Option<&str>) -> Result<(), ReadError> {
    use std::path::Path;
    let root = Path::new(root);
    if !root.is_dir() {
        return Ok(());
    }
    let unknown = || {
        ReadError::Directory(
            "cannot inspect the git -C folder; use an existing folder in this worktree".into(),
        )
    };
    let root = root.canonicalize().map_err(|_| unknown())?;
    let dir = root
        .join(cwd.unwrap_or("."))
        .canonicalize()
        .map_err(|_| unknown())?;
    if !dir.starts_with(&root) {
        return Err(unknown());
    }
    for ancestor in dir.ancestors().take_while(|dir| *dir != root) {
        match std::fs::symlink_metadata(ancestor.join(".git")) {
            Ok(_) => {
                return Err(ReadError::Directory(
                    "git -C enters a nested repository; run git from the intended worktree".into(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unknown()),
        }
        if ancestor.join("HEAD").is_file()
            && ancestor.join("objects").is_dir()
            && ancestor.join("refs").is_dir()
        {
            return Err(ReadError::Directory(
                "git -C enters a bare repository; run git from the intended worktree".into(),
            ));
        }
    }
    Ok(())
}

/// Whether `args`, the words after `git` and its global options, are exactly the
/// literal `--version`. It prints the version and reads no repository.
pub(super) fn git_version(args: &[Word]) -> bool {
    matches!(args, [only] if only.plain && only.text == "--version")
}

/// `git rm|mv|checkout|restore` write their path arguments; a few commands
/// only read.
pub(super) fn git(args: &[Word]) -> Result<Vec<String>, String> {
    let Some(subcommand) = args.first() else {
        return Err("git with no command".into());
    };
    if subcommand.text.starts_with('-') && !git_version(args) {
        return Err("git with an option before its command".into());
    }
    let rest = &args[1..];
    let sub = subcommand.text.as_str();
    if git_version(args) {
        return Ok(Vec::new());
    }
    if GIT_READ_ONLY.contains(&sub) {
        if let Some(why) = git_read_writes(sub, rest.iter().map(|a| a.text.as_str())) {
            return Err(why);
        }
        Ok(Vec::new())
    } else if git_listing(sub, rest)
        || (sub == "worktree"
            && rest
                .first()
                .is_some_and(|word| word.literal() == Ok("list")))
    {
        Ok(Vec::new())
    } else if matches!(sub, "checkout" | "restore") {
        Ok(git_restore(sub, rest)?.targets)
    } else if sub == "switch" {
        Ok(git_switch(rest)?.targets)
    } else if sub == "stash" {
        Ok(git_stash(rest)?
            .map(|restore| restore.targets)
            .unwrap_or_default())
    } else if sub == "rm" {
        let mut options_end = false;
        for word in rest {
            if !options_end && word.text == "--" {
                options_end = true;
            } else if !options_end && word.text.starts_with("--") {
                git_rm_long_option(&word.text)?;
            }
        }
        operands(rest, &[])
    } else if sub == "mv" {
        operands(rest, &[])
    } else {
        Err(format!("git {sub}"))
    }
}

/// The git commands that resolve an open base-sync conflict at `pull-request`: `git merge
/// origin/<default>`, `git merge --abort` and a plain commit with `--no-edit` or `-m`, for
/// origin's default branch `default`.
pub(crate) fn base_sync_resolution(command: &str, default: Option<&str>) -> Lone<()> {
    match lone_args(command, &["merge"]) {
        Ok(Some(args)) => {
            return match merge_resolution(&args, default) {
                Ok(()) => Lone::Form(()),
                Err(why) => Lone::Refused(why),
            };
        }
        Err(why) => return Lone::Refused(why),
        Ok(None) => {}
    }
    match lone_args(command, &["commit"]) {
        Ok(Some(args)) => match commit_resolution(&args) {
            Ok(()) => Lone::Form(()),
            Err(why) => Lone::Refused(why),
        },
        Err(why) => Lone::Refused(why),
        Ok(None) => Lone::Other,
    }
}

fn merge_resolution(args: &[Word], default: Option<&str>) -> Result<(), String> {
    let words: Vec<&str> = args
        .iter()
        .map(|word| {
            if word.ansi_escape || word.backslash {
                return Err("a word has an escape that the guard does not read".into());
            }
            word.literal()
        })
        .collect::<Result<_, String>>()?;
    if words == ["--abort"] {
        return Ok(());
    }
    let [reference] = words.as_slice() else {
        return Err("use `git merge origin/<default>` or `git merge --abort`".into());
    };
    let Some(branch) = reference.strip_prefix("origin/") else {
        return Err("merge only `origin/<default>`, not another ref".into());
    };
    let Some(default) = default else {
        return Err("the default branch of origin is not recorded".into());
    };
    if branch != default {
        return Err(format!("merge only `origin/{default}`, not another ref"));
    }
    if branch.is_empty()
        || branch.starts_with('-')
        || !branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
    {
        return Err("the merged ref must be `origin/<default>`".into());
    }
    Ok(())
}

fn commit_resolution(args: &[Word]) -> Result<(), String> {
    let mut message = false;
    let mut at = 0;
    while let Some(word) = args.get(at) {
        if word.ansi_escape || word.backslash {
            return Err("a word has an escape that the guard does not read".into());
        }
        let text = word.literal()?;
        match text {
            "-a" | "--all" | "-q" | "--quiet" => at += 1,
            "--no-edit" => {
                message = true;
                at += 1;
            }
            "-m" => {
                let value = args
                    .get(at + 1)
                    .ok_or_else(|| format!("`{text}` needs a value"))?;
                if value.ansi_escape || value.backslash || value.literal()?.is_empty() {
                    return Err(format!("`{text}` needs a nonempty literal value"));
                }
                message = true;
                at += 2;
            }
            other => {
                return Err(format!("the option or path `{other}` is not allowed"));
            }
        }
    }
    if message {
        Ok(())
    } else {
        Err("use `--no-edit` or `-m`".into())
    }
}

/// `git branch` and `git remote` in the forms that only list: `branch` with the flags
/// `-a`, `-r`, `-v`, `-vv`, `--all`, `--remotes`, `--verbose` and `--show-current`, with
/// `--list` and patterns, or with `--contains`, `--merged` or `--no-merged` and one
/// revision; `remote` bare or with `-v`, and `remote get-url NAME`. A branch name without
/// `--list` would create a branch, so no other operand passes. `--format` and `--sort` can
/// name signature fields, so they stay out.
pub(super) fn git_listing(sub: &str, rest: &[Word]) -> bool {
    let words: Option<Vec<&str>> = rest.iter().map(|word| word.literal().ok()).collect();
    let Some(words) = words else {
        return false;
    };
    if rest.iter().any(|word| word.ansi_escape) {
        return false;
    }
    match sub {
        "branch" => {
            let mut at = 0;
            let mut listing = false;
            while let Some(&word) = words.get(at) {
                match word {
                    "-a" | "-r" | "-v" | "-vv" | "--all" | "--remotes" | "--verbose"
                    | "--show-current" | "--no-color" | "--color=never" => {}
                    "--list" | "-l" => listing = true,
                    "--contains" | "--merged" | "--no-merged" | "--points-at" => {
                        listing = true;
                        match words.get(at + 1) {
                            Some(revision) if !revision.starts_with('-') => at += 1,
                            _ => return false,
                        }
                    }
                    option if option.starts_with('-') => return false,
                    // A pattern after `--list`.
                    _ if listing => {}
                    _ => return false,
                }
                at += 1;
            }
            true
        }
        "remote" => {
            matches!(words.as_slice(), [] | ["-v"] | ["--verbose"])
                || matches!(words.as_slice(), ["get-url", name] if !name.starts_with('-'))
        }
        _ => false,
    }
}

pub(super) fn git_rm_long_option(option: &str) -> Result<(), String> {
    const OPTIONS: &[&str] = &[
        "dry-run",
        "quiet",
        "cached",
        "force",
        "ignore-unmatch",
        "sparse",
        "pathspec-file-nul",
        "pathspec-from-file",
    ];
    let name = option.split_once('=').map_or(option, |(name, _)| name);
    let name = name.strip_prefix("--").unwrap_or(name);
    let name = name.strip_prefix("no-").unwrap_or(name);
    let found = if OPTIONS.contains(&name) {
        Some(name)
    } else {
        let mut matches = OPTIONS
            .iter()
            .filter(|candidate| candidate.starts_with(name));
        let first = matches.next().copied();
        if matches.next().is_some() {
            None
        } else {
            first
        }
    };
    match found {
        Some("pathspec-from-file") => {
            Err("git rm --pathspec-from-file has unknown paths; name the paths directly".into())
        }
        Some(_) if !option.contains('=') => Ok(()),
        _ => Err(format!(
            "unknown or ambiguous git rm option {option}; use a supported plain option"
        )),
    }
}

#[derive(Default)]
pub(super) struct Removal {
    pub(super) operands: Vec<String>,
    pub(super) places: Vec<String>,
    pub(super) worktree: bool,
}

pub(super) fn recursive_removal(words: &[Word]) -> Result<Removal, String> {
    let program = program_name(&words[0])?;
    let git = program == "git" && words.get(1).is_some_and(|word| word.text == "rm");
    let args = if program == "rm" {
        &words[1..]
    } else if git {
        &words[2..]
    } else {
        return Ok(Removal::default());
    };
    let recursive = args
        .iter()
        .take_while(|word| word.text != "--")
        .any(|word| {
            let text = word.text.as_str();
            if text.starts_with("--") {
                !git && "--recursive".starts_with(text)
            } else {
                text.starts_with('-')
                    && text[1..].contains(if git { &['r'][..] } else { &['r', 'R'][..] })
            }
        });
    let mut removal = Removal::default();
    let mut pathspecs = Vec::new();
    for operand in operands(args, &[])? {
        if git
            && (operand.starts_with(':')
                || operand.contains(['*', '?', '[', '\\'])
                || recursive && operand.split('/').any(|part| part == ".."))
        {
            pathspecs.push(operand);
        } else if recursive {
            removal.operands.push(operand);
        }
    }
    let (places, worktree) = pathspec_places(&pathspecs);
    removal.places = places.into_iter().map(|place| place.raw).collect();
    removal.worktree = worktree;
    Ok(removal)
}

#[derive(Default)]
pub(super) struct GitRestore {
    pub(super) targets: Vec<String>,
    pub(super) places: Vec<PathspecPlace>,
    pub(super) worktree: bool,
    /// The revisions that the files may come from: `--source` of `git restore`, or the
    /// tree-ish of `git checkout`. Empty when git restores from the index.
    pub(super) sources: Vec<String>,
    /// The first operand of `git checkout` without `--`. Git reads it as a tree-ish
    /// when it names one, and as a pathspec otherwise.
    pub(super) maybe_source: Option<String>,
    /// The pathspecs for the Cargo config check: the targets, and `.` for a switch.
    pub(super) pathspecs: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) enum GitRestoreOption {
    Flag,
    Value,
    OptionalValue,
}

/// Git 2.56's checkout/restore option lists, including their negated forms.
/// Keep the complete lists: an omitted name could make a prefix falsely unique.
pub(super) fn git_restore_long_option(
    checkout: bool,
    option: &str,
) -> Result<(&'static str, GitRestoreOption, bool), String> {
    use GitRestoreOption::*;
    const COMMON: &[(&str, GitRestoreOption)] = &[
        ("quiet", Flag),
        ("recurse-submodules", OptionalValue),
        ("progress", Flag),
        ("merge", Flag),
        ("conflict", Value),
        ("ours", Flag),
        ("theirs", Flag),
        ("patch", Flag),
        ("unified", Value),
        ("inter-hunk-context", Value),
        ("ignore-skip-worktree-bits", Flag),
        ("pathspec-from-file", Value),
        ("pathspec-file-nul", Flag),
    ];
    const CHECKOUT: &[(&str, GitRestoreOption)] = &[
        ("guess", Flag),
        ("overlay", Flag),
        ("auto-advance", Flag),
        ("detach", Flag),
        ("track", OptionalValue),
        ("force", Flag),
        ("orphan", Value),
        ("overwrite-ignore", Flag),
        ("ignore-other-worktrees", Flag),
    ];
    const RESTORE: &[(&str, GitRestoreOption)] = &[
        ("source", Value),
        ("staged", Flag),
        ("worktree", Flag),
        ("ignore-unmerged", Flag),
        ("overlay", Flag),
    ];
    let name = option.strip_prefix("--").unwrap_or(option);
    let (name, negated) = name
        .strip_prefix("no-")
        .map_or((name, false), |name| (name, true));
    let options = COMMON
        .iter()
        .chain(if checkout { CHECKOUT } else { RESTORE });
    let mut found = None;
    let mut ambiguous = false;
    for &(candidate, kind) in options {
        if negated
            && matches!(
                candidate,
                "ours" | "theirs" | "unified" | "inter-hunk-context"
            )
        {
            continue;
        }
        if candidate == name {
            return Ok((candidate, if negated { Flag } else { kind }, negated));
        }
        if candidate.starts_with(name) {
            ambiguous |= found.is_some();
            found = Some((candidate, if negated { Flag } else { kind }, negated));
        }
    }
    if ambiguous {
        return Err(format!(
            "ambiguous git option {option}; spell out the option"
        ));
    }
    found.ok_or_else(|| format!("unknown git option {option}; use a supported plain option"))
}

pub(super) fn git_restore_value(
    sub: &str,
    name: &str,
    attached: Option<&str>,
    args: &mut std::slice::Iter<'_, Word>,
) -> Result<String, String> {
    let value = match attached {
        Some(value) => value,
        None => args
            .next()
            .ok_or_else(|| format!("git {sub} {name} needs a value"))?
            .literal()?,
    };
    if value.is_empty() || value.starts_with('-') {
        return Err(format!("git {sub} {name} needs a plain nonempty value"));
    }
    Ok(value.to_string())
}

/// Git pathspecs may restore links absent from disk, not just ordinary files.
pub(super) fn git_restore(sub: &str, args: &[Word]) -> Result<GitRestore, String> {
    let checkout = sub == "checkout";
    let mut restore = GitRestore::default();
    let mut args = args.iter();
    let mut options_end = false;
    let mut branch_without_start = false;
    let mut ref_before_end = false;
    let mut forced = false;
    let mut patch = false;
    while let Some(word) = args.next() {
        let text = word.literal()?;
        if !options_end && text == "--" {
            options_end = true;
            if checkout {
                // The last operand before -- is a ref, never a pathspec.
                if let Some(source) = restore.targets.pop() {
                    restore.sources.push(source);
                    ref_before_end = true;
                }
            }
        } else if !options_end && text.starts_with("--") {
            let (name, attached) = text
                .split_once('=')
                .map_or((text, None), |(name, value)| (name, Some(value)));
            let (name, kind, negated) = git_restore_long_option(checkout, name)?;
            if name == "pathspec-from-file" && !negated {
                return Err(format!(
                    "git {sub} --pathspec-from-file has unknown paths; name the paths directly"
                ));
            }
            branch_without_start |= checkout && !negated && matches!(name, "orphan" | "detach");
            match name {
                "force" => forced = !negated,
                "patch" => patch = !negated,
                _ => {}
            }
            match kind {
                GitRestoreOption::Value => {
                    let value = git_restore_value(sub, name, attached, &mut args)?;
                    if !checkout && name == "source" {
                        restore.sources.push(value);
                    }
                }
                GitRestoreOption::Flag if attached.is_some() => {
                    return Err(format!("git {sub} --{name} takes no value"));
                }
                _ => {}
            }
        } else if !options_end && text.starts_with('-') && text != "-" {
            for (at, flag) in text[1..].char_indices() {
                branch_without_start |= checkout && matches!(flag, 'b' | 'B' | 'd');
                forced |= checkout && flag == 'f';
                patch |= flag == 'p';
                if flag == 'U' || checkout && matches!(flag, 'b' | 'B') || !checkout && flag == 's'
                {
                    let value = &text[1 + at + flag.len_utf8()..];
                    let value = git_restore_value(
                        sub,
                        &format!("-{flag}"),
                        (!value.is_empty()).then_some(value),
                        &mut args,
                    )?;
                    if !checkout && flag == 's' {
                        restore.sources.push(value);
                    }
                    break;
                }
            }
        } else {
            restore.targets.push(text.into());
        }
    }
    // Without `--`, `git checkout` reads its first operand as a tree-ish when it names
    // one. The first operand may then be a source too. A lone operand that names a
    // revision switches the whole worktree to it.
    restore.pathspecs = restore.targets.clone();
    if checkout && !options_end && !restore.targets.is_empty() {
        restore.maybe_source = Some(restore.targets[0].clone());
        if restore.targets.len() == 1 {
            restore.pathspecs.push(".".into());
        }
    }
    restore.worktree = if checkout {
        (!options_end && restore.targets.len() == 1)
            || (restore.targets.is_empty() && (!branch_without_start || forced || ref_before_end))
    } else {
        patch && restore.targets.is_empty()
    };
    let (places, worktree) = pathspec_places(&restore.targets);
    restore.places = places;
    restore.worktree |= worktree;
    Ok(restore)
}

/// Whether `sub` is a git command whose `-C` folder the guard checks: it changes files of
/// the worktree that it runs in.
pub(super) fn git_worktree_writer(sub: &str) -> bool {
    matches!(
        sub,
        "rm" | "mv" | "restore" | "checkout" | "switch" | "stash"
    )
}

/// `git switch -c <new-branch> [<start>]`: the one form of `git switch` that the guard reads. It
/// writes no path. With a start point it can change any file that differs there, as
/// `git checkout -b <new-branch> <start>` does.
pub(super) fn git_switch(args: &[Word]) -> Result<GitRestore, String> {
    let mut created = false;
    let mut start: Vec<String> = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = literal_word(word)?;
        match text {
            "-q" | "--quiet" => {}
            "-c" | "--create" => {
                if created {
                    return Err("git switch names a new branch twice".into());
                }
                created = true;
                let name = literal_word(
                    words
                        .next()
                        .ok_or_else(|| format!("git switch {text} needs a branch name"))?,
                )?;
                if name.is_empty() || name.starts_with('-') {
                    return Err(format!(
                        "git switch {text} needs a branch name, not `{name}`"
                    ));
                }
            }
            _ if text.starts_with('-') => {
                return Err(format!(
                    "git switch {text}; the guard reads only `git switch -c <new-branch> [<start>]`"
                ));
            }
            _ => start.push(text.into()),
        }
    }
    if !created || start.len() > 1 {
        return Err("git switch without -c, or with more than one start point".into());
    }
    let mut restore = GitRestore {
        worktree: !start.is_empty(),
        ..GitRestore::default()
    };
    if !start.is_empty() {
        restore.pathspecs.push(".".into());
    }
    restore.sources = start;
    Ok(restore)
}

/// `git stash [push] [-q] [-k] [-m <message>] [-- <pathspec>...]` restores the paths to `HEAD`,
/// as `git checkout HEAD -- <pathspec>...` does, so it is read as that restore. `git stash list`
/// and `git stash show` only read: they give `None`. Every other stash command, including
/// `pop`, `apply` and `drop`, is unknown, and so are `-u`, `-a` and `-p`.
pub(super) fn git_stash(args: &[Word]) -> Result<Option<GitRestore>, String> {
    let first = args.first().map(|word| word.text.as_str());
    if matches!(first, Some("list" | "show")) {
        // `git stash list` takes the options of `git log`, and `show` those of `git show`.
        let mut as_log = args.to_vec();
        as_log[0].text = if first == Some("list") { "log" } else { "show" }.into();
        return if git_read_unsafe_options(&as_log) {
            Err(format!(
                "git stash {} with an option that can run a program or write a file",
                args[0].text
            ))
        } else {
            Ok(None)
        };
    }
    let options = match first {
        None => args,
        Some("push") => &args[1..],
        Some(text) if text.starts_with('-') => args,
        Some(other) => return Err(format!("git stash {other}")),
    };
    let mut pathspecs = vec![{
        let mut end = Word::new();
        end.text = "--".into();
        end
    }];
    let mut words = options.iter();
    while let Some(word) = words.next() {
        let text = literal_word(word)?;
        if text == "--" {
            pathspecs.extend(words.by_ref().cloned());
            break;
        }
        match text {
            "-q" | "--quiet" | "-k" | "--keep-index" | "--no-keep-index" => {}
            "-m" | "--message" => {
                let message = literal_word(
                    words
                        .next()
                        .ok_or_else(|| format!("git stash {text} needs a message"))?,
                )?;
                if message.starts_with('-') {
                    return Err(format!("git stash {text} needs a message, not `{message}`"));
                }
            }
            _ if text.starts_with("--message=") => {}
            _ if text.starts_with('-') => {
                return Err(format!(
                    "git stash {text}; the guard reads only -q, -k and -m, and a stash of untracked files is not read"
                ));
            }
            _ => {
                return Err(
                    "git stash with a pathspec before `--`; put the pathspecs after `--`".into(),
                );
            }
        }
    }
    let mut restore = git_restore("checkout", &pathspecs)?;
    restore.sources.push("HEAD".into());
    Ok(Some(restore))
}

pub(super) struct PathspecPlace {
    pub(super) raw: String,
    pub(super) glob: bool,
}

pub(super) fn pathspec_places(paths: &[String]) -> (Vec<PathspecPlace>, bool) {
    let mut places = Vec::new();
    let mut worktree = false;
    for path in paths {
        if path.starts_with(':') {
            worktree = true;
        } else if let Some(glob) = path.find(['*', '?', '[', '\\']) {
            if path[glob..].split('/').any(|part| part == "..") {
                worktree = true;
                continue;
            }
            let folder = path[..glob].rsplit_once('/').map_or(".", |(folder, _)| {
                if folder.is_empty() { "/" } else { folder }
            });
            places.push(PathspecPlace {
                raw: folder.into(),
                glob: true,
            });
        } else {
            places.push(PathspecPlace {
                raw: path.clone(),
                glob: false,
            });
        }
    }
    (places, worktree)
}

#[cfg(test)]
mod verbatim_folder_tests {
    use super::*;

    fn words(command: &str) -> Vec<Word> {
        let mut commands = split_commands(tokenise(command).unwrap()).unwrap();
        commands.remove(0).words
    }

    const WINDOWS_ROOT: &str = r"C:\work\repo";

    #[test]
    fn the_settings_scan_reads_a_verbatim_drive_folder_as_one_exact_folder() {
        let words = words(r"git -C '\\?\D:\home\x\.config' status");
        let (_, folders, ambiguous) = git_global_options(
            &words,
            &vec![Some("src".into())],
            Some(WINDOWS_ROOT),
            true,
            true,
        )
        .unwrap();
        assert!(!ambiguous);
        assert_eq!(folders, vec![Some(r"\\?\D:\home\x\.config".to_string())]);
    }

    #[test]
    fn every_other_rooted_folder_stays_ambiguous() {
        // The guard's own decision does not read the verbatim form.
        let verbatim = words(r"git -C '\\?\D:\home\x' status");
        assert!(
            git_global_options(&verbatim, &vec![None], Some(WINDOWS_ROOT), true, false).is_err()
        );
        let (_, _, ambiguous) =
            git_global_options(&verbatim, &vec![None], Some(WINDOWS_ROOT), false, false).unwrap();
        assert!(ambiguous);
        // A share, a drive-relative or a rooted folder is not one exact folder on a drive.
        for command in [
            r"git -C '\\?\UNC\server\share' status",
            r"git -C '\\?\D:' status",
            r"git -C '\\server\share' status",
            r"git -C '\outside' status",
            "git -C /outside status",
        ] {
            let words = words(command);
            assert!(
                git_global_options(&words, &vec![None], Some(WINDOWS_ROOT), true, true).is_err(),
                "{command}"
            );
        }
    }

    #[test]
    fn a_posix_root_keeps_a_verbatim_spelling_as_a_relative_name() {
        let words = words(r"git -C '\\?\D:\x' status");
        let (_, folders, ambiguous) = git_global_options(
            &words,
            &vec![Some("src".into())],
            Some("/work/repo"),
            true,
            true,
        )
        .unwrap();
        assert!(!ambiguous);
        assert_eq!(folders, vec![Some(r"src/\\?\D:\x".to_string())]);
    }
}
