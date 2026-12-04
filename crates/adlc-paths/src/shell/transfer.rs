//! Source and destination operands of copy and move commands.

use super::*;

#[derive(Clone)]
pub(super) struct TransferOperands {
    pub(super) sources: Vec<String>,
    pub(super) bsd_operands: Vec<String>,
    pub(super) destination: String,
    pub(super) folder: bool,
    pub(super) no_directory: bool,
    pub(super) backup_suffix: Option<String>,
    pub(super) keeps_links: bool,
    pub(super) parents: bool,
    pub(super) recursive: bool,
    pub(super) moving: bool,
    pub(super) target_directory: bool,
    pub(super) follows_source_links: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Dereference {
    Keep,
    Sources,
    All,
}

impl TransferOperands {
    pub(super) fn source_folders(
        &self,
        root: Option<&str>,
        cwd: &Option<String>,
        earlier_command: bool,
    ) -> Result<Vec<bool>, ReadError> {
        self.sources
            .iter()
            .map(|source| {
                if !self.recursive || self.destination.is_empty() {
                    return Ok(true);
                }
                source_is_folder(
                    root,
                    cwd,
                    source,
                    self.follows_source_links,
                    earlier_command,
                )
            })
            .collect()
    }

    pub(super) fn subtrees(&self, folders: &[bool]) -> Vec<String> {
        if !self.recursive {
            return Vec::new();
        }
        // Uncertain options retain every literal operand, not a guessed dest.
        if self.destination.is_empty() {
            return self.sources.clone();
        }
        let sources: Vec<_> = self
            .sources
            .iter()
            .zip(folders)
            .filter_map(|(source, folder)| folder.then_some(source))
            .collect();
        if sources.is_empty() {
            return Vec::new();
        }
        let mut paths = Vec::new();
        if self.no_directory {
            paths.push(self.destination.clone());
        } else if self.parents {
            paths.extend(sources.iter().flat_map(|source| self.places(source)));
        } else {
            if self.sources.len() == 1 && !self.target_directory {
                paths.push(self.destination.clone());
            }
            for source in &sources {
                let name = source
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("");
                // Keep . and .. in the joined path: resolution checks both
                // text and disk parents rather than losing a symlink's parent.
                paths.push(format!("{}/{name}", self.destination.trim_end_matches('/')));
                if source.ends_with('/') || source.ends_with("/.") {
                    paths.push(self.destination.clone());
                }
            }
        }
        if self.moving {
            paths.extend(sources.into_iter().cloned());
        }
        paths
    }

    pub(super) fn write_destinations(
        &self,
        root: Option<&str>,
        cwd: &Option<String>,
        folders: &[bool],
        earlier_command: bool,
    ) -> Result<Vec<Target>, ReadError> {
        let mut paths = Vec::new();
        for (source, folder) in self.sources.iter().zip(folders) {
            if *folder {
                if self.folder {
                    paths.extend(self.places(source).iter().map(|raw| target(raw, cwd)));
                } else {
                    paths.push(target(&self.destination, cwd));
                }
            } else if self.no_directory || self.parents {
                paths.extend(self.places(source).iter().map(|raw| target(raw, cwd)));
            } else {
                // Unlike a folder transfer, a file writes one concrete entry,
                // not every path below the destination folder.
                let folders = if self.folder {
                    vec![target(&self.destination, cwd)]
                } else {
                    destination_is_folder(root, cwd, &self.destination, earlier_command)?
                };
                if !folders.is_empty() {
                    let name = source
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or("");
                    for folder in folders {
                        paths.push(target(
                            &format!("{}/{name}", folder.raw.trim_end_matches('/')),
                            &folder.cwd,
                        ));
                    }
                } else {
                    paths.push(target(&self.destination, cwd));
                }
            }
        }
        Ok(paths)
    }

    pub(super) fn places(&self, source: &str) -> Vec<String> {
        if self.parents {
            let mut source = source;
            while let Some(rest) = source.strip_prefix("./") {
                source = rest;
            }
            return vec![format!(
                "{}/{source}",
                self.destination.trim_end_matches('/')
            )];
        }
        let mut paths = Vec::new();
        if !self.folder {
            paths.push(self.destination.clone());
        }
        if !self.no_directory {
            let name = source
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            paths.push(format!("{}/{name}", self.destination.trim_end_matches('/')));
        }
        paths
    }

    pub(super) fn carried(&self, cwd: &Option<String>) -> Vec<Carried> {
        self.sources
            .iter()
            .map(|source| Carried {
                source: target(source, cwd),
                places: self
                    .places(source)
                    .iter()
                    .map(|raw| target(raw, cwd))
                    .collect(),
            })
            .collect()
    }

    pub(super) fn destinations(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for source in &self.sources {
            for path in self.places(source) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        paths
    }

    pub(super) fn backup_destinations(
        &self,
        root: Option<&str>,
        cwd: &Option<String>,
    ) -> Vec<String> {
        if !self.folder
            && !self.no_directory
            && let Some(root) = root
            && let Ok(meta) = std::fs::metadata(
                std::path::Path::new(root)
                    .join(cwd.as_deref().unwrap_or(""))
                    .join(&self.destination),
            )
        {
            if !meta.is_dir() {
                return vec![self.destination.clone()];
            }
            return self
                .sources
                .iter()
                .map(|source| {
                    let name = source
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or("");
                    format!("{}/{name}", self.destination.trim_end_matches('/'))
                })
                .collect();
        }
        // No root or no entry on disk: either file or folder form may run.
        self.destinations()
    }
}

pub(super) fn sets_backup_environment(command: &Command) -> bool {
    let words = if command
        .words
        .first()
        .is_some_and(|word| word.text == "export")
    {
        &command.words[1..]
    } else {
        &command.words[..]
    };
    for word in words {
        let Some((name, _)) = word.text.split_once('=') else {
            break;
        };
        if matches!(
            name.trim_end_matches('+'),
            "SIMPLE_BACKUP_SUFFIX" | "VERSION_CONTROL"
        ) {
            return true;
        }
    }
    false
}

#[derive(Default)]
pub(super) struct Backups {
    pub(super) requested: bool,
    pub(super) control: Option<bool>,
    pub(super) suffix: Option<String>,
}

impl Backups {
    pub(super) fn control(&mut self, value: Option<&str>) -> Result<(), String> {
        self.control = Some(match value {
            None | Some("" | "simple" | "never") => true,
            Some("none" | "off") => false,
            _ => return Err("backup numbers depend on disk contents; use --backup=simple with an explicit suffix".into()),
        });
        Ok(())
    }

    pub(super) fn suffix(&mut self, value: String) -> Result<(), String> {
        if value.is_empty() {
            return Err("the backup suffix is empty; give --suffix a plain nonempty value".into());
        }
        self.requested = true;
        // GNU uses the default suffix when a supplied suffix contains a slash.
        self.suffix = Some(if value.contains('/') {
            "~".into()
        } else {
            value
        });
        Ok(())
    }

    pub(super) fn simple_suffix(self) -> Option<String> {
        self.control
            .unwrap_or(self.requested)
            .then(|| self.suffix.unwrap_or_else(|| "~".into()))
    }
}

#[derive(Clone, Copy)]
pub(super) enum TransferOption {
    Flag,
    Value,
    OptionalValue,
    Directory,
    Mkdir,
}

pub(super) fn long_transfer_option(program: &str, option: &str) -> Option<TransferOption> {
    use TransferOption::*;
    if program == "git" {
        return matches!(
            option,
            "--force" | "--dry-run" | "--verbose" | "--skip-errors" | "--sparse"
        )
        .then_some(Flag);
    }
    match option {
        "--target-directory" => Some(Directory),
        "--suffix" => Some(Value),
        "--backup" => Some(OptionalValue),
        "--verbose" | "--no-target-directory" | "--help" | "--version" => Some(Flag),
        "--force" | "--interactive" | "--no-clobber" if matches!(program, "cp" | "mv") => {
            Some(Flag)
        }
        "--update" if matches!(program, "cp" | "mv") => Some(OptionalValue),
        "--archive"
        | "--link"
        | "--symbolic-link"
        | "--recursive"
        | "--no-dereference"
        | "--dereference"
        | "--parents"
        | "--one-file-system"
        | "--remove-destination"
        | "--strip-trailing-slashes"
        | "--copy-contents"
        | "--debug"
            if program == "cp" =>
        {
            Some(Flag)
        }
        "--no-preserve" | "--sparse" if program == "cp" => Some(Value),
        "--preserve" | "--reflink" if program == "cp" => Some(OptionalValue),
        "--strip-trailing-slashes" | "--exchange" | "--no-copy" | "--debug" | "--context"
            if program == "mv" =>
        {
            Some(Flag)
        }
        "--context" if matches!(program, "cp" | "install") => Some(OptionalValue),
        "--directory" if program == "install" => Some(Mkdir),
        "--mode" | "--owner" | "--group" | "--strip-program" if program == "install" => Some(Value),
        "--compare" | "--preserve-timestamps" | "--strip" | "--preserve-context" | "--debug"
            if program == "install" =>
        {
            Some(Flag)
        }
        _ => None,
    }
}

pub(super) fn short_transfer_option(program: &str, flag: char) -> Option<TransferOption> {
    use TransferOption::*;
    if program == "git" {
        return "fnvk".contains(flag).then_some(Flag);
    }
    match flag {
        'S' => Some(Value),
        't' => Some(Directory),
        'b' | 'v' | 'T' => Some(Flag),
        'd' if program == "install" => Some(Mkdir),
        'm' | 'o' | 'g' if program == "install" => Some(Value),
        c if program == "cp" && "aRrfinpdHLPulsxZ".contains(c) => Some(Flag),
        c if program == "mv" && "finuZ".contains(c) => Some(Flag),
        c if program == "install" && "cCDpsZ".contains(c) => Some(Flag),
        _ => None,
    }
}

/// Broad scans only block wrapped copies whose options can carry links.
pub(crate) fn copy_may_carry_links<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(word) = args.next() {
        if word == "--" {
            break;
        }
        if word.starts_with("--") {
            let (name, value) = word
                .split_once('=')
                .map_or((word, None), |(name, value)| (name, Some(value)));
            if matches!(
                name,
                "--recursive" | "--archive" | "--no-dereference" | "--link" | "--symbolic-link"
            ) || name == "--preserve"
                && value.is_some_and(|value| {
                    value.split(',').any(|part| matches!(part, "links" | "all"))
                })
            {
                return true;
            }
            if value.is_none()
                && matches!(
                    long_transfer_option("cp", name),
                    Some(TransferOption::Value | TransferOption::Directory)
                )
            {
                args.next();
            }
        } else if let Some(cluster) = word.strip_prefix('-') {
            for (at, flag) in cluster.char_indices() {
                if "rRaPdls".contains(flag) {
                    return true;
                }
                if matches!(
                    short_transfer_option("cp", flag),
                    Some(TransferOption::Value | TransferOption::Directory)
                ) {
                    if at + flag.len_utf8() == cluster.len() {
                        args.next();
                    }
                    break;
                }
            }
        }
    }
    false
}

/// Unknown options may consume words that look like other options. Preserve
/// the old path checks and every literal operand, including skipped values.
pub(super) fn conservative_transfer(
    program: &str,
    args: &[Word],
    paths: &[String],
) -> TransferOperands {
    let mut sources = paths.to_vec();
    let mut options_end = false;
    for word in args {
        let Ok(text) = word.literal() else { continue };
        if !options_end && text == "--" {
            options_end = true;
            continue;
        }
        let candidate = if options_end || !text.starts_with('-') || text == "-" {
            Some(text)
        } else {
            text.split_once('=')
                .map(|(_, value)| value)
                .filter(|value| !value.is_empty())
        };
        if let Some(path) = candidate
            && !sources.iter().any(|source| source == path)
        {
            sources.push(path.into());
        }
    }
    TransferOperands {
        sources,
        bsd_operands: Vec::new(),
        destination: String::new(),
        folder: false,
        no_directory: false,
        backup_suffix: None,
        keeps_links: true,
        parents: false,
        recursive: matches!(program, "cp" | "mv" | "git"),
        moving: matches!(program, "mv" | "git"),
        target_directory: false,
        follows_source_links: false,
    }
}

/// Destination folders receive files; they do not carry their own contents away.
pub(super) fn transfer_operands(
    words: &[Word],
    paths: &[String],
) -> Result<Option<TransferOperands>, ReadError> {
    let program = program_name(&words[0])?;
    let args = match program {
        "cp" | "mv" | "install" => &words[1..],
        "git" if words.get(1).is_some_and(|word| word.text == "mv") => &words[2..],
        _ => return Ok(None),
    };
    let operands = args;
    let mut args = args.iter();
    let mut files = Vec::new();
    let mut first_file = None;
    let mut late_dash = false;
    let mut directory = None;
    let mut mkdir = false;
    let mut options_end = false;
    let mut uncertain = false;
    let mut no_directory = false;
    let mut parents = false;
    let mut backups = Backups::default();
    let mut keeps_links = matches!(program, "mv" | "git");
    let mut recursive = matches!(program, "mv" | "git");
    let mut hard_links = false;
    let mut dereference = None;
    while let Some(word) = args.next() {
        let text = word.text.as_str();
        late_dash |= matches!(program, "cp" | "mv") && !files.is_empty() && text.starts_with('-');
        if options_end || !text.starts_with('-') || text == "-" {
            match word.literal() {
                Ok(path) => {
                    first_file.get_or_insert(operands.len() - args.len() - 1);
                    files.push(path.to_string());
                }
                Err(_) => uncertain = true,
            }
        } else if text == "--" {
            options_end = true;
        } else if text.starts_with("--") {
            let (name, value) = text
                .split_once('=')
                .map_or((text, None), |(name, value)| (name, Some(value)));
            if program != "git"
                && !files.is_empty()
                && ["--target-directory", "--no-target-directory"]
                    .iter()
                    .any(|option| option.starts_with(name))
            {
                // Some hosts stop reading options at the first operand.
                uncertain = true;
            }
            let Some(kind) = long_transfer_option(program, name) else {
                if program != "git"
                    && ["--backup", "--suffix"]
                        .iter()
                        .any(|option| option.starts_with(name))
                {
                    return Err("the backup option is abbreviated; spell out --backup and --suffix so their writes can be checked".into());
                }
                uncertain = true;
                continue;
            };
            if value.is_some() && matches!(kind, TransferOption::Flag | TransferOption::Mkdir) {
                uncertain = true;
                continue;
            }
            if program != "git" {
                match name {
                    "--backup" => {
                        word.literal()?;
                        backups.control(value)?;
                    }
                    "--no-target-directory" => no_directory = true,
                    "--parents" => parents = true,
                    _ => {}
                }
            }
            if program == "cp" {
                recursive |= matches!(name, "--archive" | "--recursive");
                match name {
                    "--archive" | "--no-dereference" => dereference = Some(Dereference::Keep),
                    "--dereference" => dereference = Some(Dereference::All),
                    "--recursive" => keeps_links = true,
                    "--link" => hard_links = true,
                    _ => {}
                }
            }
            match kind {
                TransferOption::Mkdir => mkdir = true,
                TransferOption::Directory => {
                    directory = match value {
                        Some(value) => attached(word, value).ok(),
                        None => args
                            .next()
                            .and_then(|word| word.literal().ok())
                            .map(str::to_string),
                    };
                    uncertain |= directory.as_deref().is_none_or(str::is_empty);
                }
                TransferOption::Value if name == "--suffix" => {
                    let suffix = match value {
                        Some(value) => attached(word, value)?,
                        None => args
                            .next()
                            .ok_or("the backup suffix is missing; give --suffix a plain value")?
                            .literal()?
                            .to_string(),
                    };
                    backups.suffix(suffix)?;
                }
                TransferOption::Value if value.is_none() => uncertain |= args.next().is_none(),
                _ => {}
            }
        } else if let Some(cluster) = text.strip_prefix('-') {
            for (at, flag) in cluster.char_indices() {
                let rest = &cluster[at + flag.len_utf8()..];
                if program != "git" {
                    uncertain |= !files.is_empty() && matches!(flag, 't' | 'T');
                    match flag {
                        'b' => backups.control(None)?,
                        'T' => no_directory = true,
                        _ => {}
                    }
                }
                if program == "cp" {
                    recursive |= matches!(flag, 'a' | 'r' | 'R');
                    match flag {
                        'P' | 'a' | 'd' => dereference = Some(Dereference::Keep),
                        'H' => dereference = Some(Dereference::Sources),
                        'L' => dereference = Some(Dereference::All),
                        'R' | 'r' => keeps_links = true,
                        'l' => hard_links = true,
                        _ => {}
                    }
                }
                match short_transfer_option(program, flag) {
                    Some(TransferOption::Mkdir) => mkdir = true,
                    Some(TransferOption::Directory) => {
                        directory = if rest.is_empty() {
                            args.next()
                                .and_then(|word| word.literal().ok())
                                .map(str::to_string)
                        } else {
                            attached(word, rest).ok()
                        };
                        uncertain |= directory.as_deref().is_none_or(str::is_empty);
                        break;
                    }
                    Some(TransferOption::Value) if flag == 'S' => {
                        let suffix = if rest.is_empty() {
                            args.next()
                                .ok_or("the backup suffix is missing; give -S a plain value")?
                                .literal()?
                                .to_string()
                        } else {
                            attached(word, rest)?
                        };
                        backups.suffix(suffix)?;
                        break;
                    }
                    Some(TransferOption::Value) => {
                        if rest.is_empty() {
                            uncertain |= args.next().is_none();
                        }
                        break;
                    }
                    None => uncertain = true,
                    _ => {}
                }
            }
        }
    }
    let backup_suffix = backups.simple_suffix();
    if backup_suffix.is_some() && (uncertain || parents) {
        return Err("the backup destinations are not known; use plain copy or move options with an explicit simple suffix".into());
    }
    // BSD stops reading options at the first file. Keep these possible operands
    // alongside the GNU reading, including option values and a later `--`.
    let bsd_operands = if late_dash {
        operands[first_file.unwrap()..]
            .iter()
            .map(|word| word.literal().map(str::to_string))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    if uncertain {
        let mut transfer = conservative_transfer(program, operands, paths);
        transfer.bsd_operands = bsd_operands;
        return Ok(Some(transfer));
    }
    if mkdir {
        return Ok(None);
    }
    let target_directory = directory.is_some();
    let (destination, folder) = if let Some(dir) = directory {
        (dir, true)
    } else if let Some(dest) = files.pop() {
        let folder = files.len() > 1 || matches!(dest.rsplit('/').next(), Some("" | "." | ".."));
        (dest, folder)
    } else {
        return Ok(None);
    };
    if parents
        && files.iter().any(|source| {
            source.starts_with('/')
                || has_drive(source)
                || source.split('/').any(|part| part == "..")
        })
    {
        return Err(ReadError::Link("--parents with an absolute source or a `..` segment has unsupported destinations; use a repository-relative source without `..`, or copy without --parents in a separate command".into()));
    }
    if no_directory && (files.len() > 1 || target_directory || parents) {
        return Err("the destination is both a folder and -T; name one file or remove -T".into());
    }
    let folder = !no_directory && (folder || parents);
    Ok(Some(TransferOperands {
        sources: files,
        bsd_operands,
        destination,
        folder,
        no_directory,
        backup_suffix,
        // BSD hard-link copies can keep symlinks even with -L. Checking the
        // carried links also guards GNU copies that hard-link their targets.
        // -H follows operand links, but links inside a copied folder stay links.
        keeps_links: hard_links
            || dereference.map_or(keeps_links, |mode| !matches!(mode, Dereference::All)),
        parents,
        recursive,
        moving: matches!(program, "mv" | "git"),
        target_directory,
        follows_source_links: matches!(dereference, Some(Dereference::Sources | Dereference::All)),
    }))
}

#[cfg(test)]
mod carry_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn file_children_use_only_the_destination_spellings_that_are_folders() {
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src/a/b", "repo/src/a/dest"],
                "files": ["repo/src/dest"],
                "symlinks": [{"path": "repo/src/ab", "target": "a/b"}]
            }
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        let transfer = transfer("cp file dest");
        let cwd = Some("src/ab/..".into());
        assert_eq!(
            transfer
                .write_destinations(Some(root), &cwd, &[false], false)
                .unwrap(),
            vec![target("dest/file", &Some("src/a".into()))],
        );
        std::fs::remove_file(std::path::Path::new(root).join("src/dest")).unwrap();
        std::fs::create_dir(std::path::Path::new(root).join("src/dest")).unwrap();
        assert_eq!(
            transfer
                .write_destinations(Some(root), &cwd, &[false], false)
                .unwrap(),
            vec![
                target("dest/file", &Some("src/a".into())),
                target("src/dest/file", &None),
            ],
        );
        std::fs::remove_dir(std::path::Path::new(root).join("src/a/dest")).unwrap();
        std::fs::write(std::path::Path::new(root).join("src/a/dest"), "").unwrap();
        assert_eq!(
            transfer
                .write_destinations(Some(root), &cwd, &[false], false)
                .unwrap(),
            vec![target("src/dest/file", &None)],
        );
    }

    #[test]
    fn recursive_hard_link_sources_keep_their_working_folder() {
        let mut input = serde_json::json!({"fixture": {"dirs": ["repo/work/tests/unit"]}});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        for command in ["cp -rl tests/unit src/u", "cp --link -R tests/unit src/u"] {
            let line = read_checked(command, Some("work"), root.to_str()).unwrap();
            assert_eq!(
                line.commands[0].hard_link_sources,
                vec![target("tests/unit", &Some("work".into()))]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn folder_checks_keep_logical_cd_through_a_root_alias() {
        let mut input = serde_json::json!({"fixture": {
            "dirs": ["repo/src/a/b", "repo/src/folder"],
            "symlinks": [
                {"path": "repo/src/ab", "target": "a/b"},
                {"path": "alias", "target": "repo"}
            ]
        }});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let real = fixture.path.canonicalize().unwrap().join("repo");
        let alias = fixture.path.canonicalize().unwrap().join("alias");
        for (root, cd_root) in [(&real, &alias), (&alias, &real)] {
            let cwd = Some(format!("{}/src/ab/..", cd_root.display()));
            assert!(source_is_folder(root.to_str(), &cwd, "folder", false, false).unwrap());
            let folders = destination_is_folder(root.to_str(), &cwd, "folder", false).unwrap();
            assert_eq!(folders, vec![target("src/folder", &None)]);
            let missing = format!("{}/src/missing", cd_root.display());
            assert_eq!(
                logical_cwd(root.to_str().unwrap(), Some(&missing)).unwrap(),
                Some("src/missing".into())
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unplaced_logical_cd_never_loses_its_candidate_silently() {
        let mut input = serde_json::json!({"fixture": {
            "dirs": ["repo/src/a/b"],
            "symlinks": [{"path": "entry", "target": "repo"}]
        }});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let cwd = format!(
            "{}/entry/..",
            fixture.path.canonicalize().unwrap().display()
        );
        assert!(matches!(
            logical_cwd(root.to_str().unwrap(), Some(&cwd)),
            Err(ReadError::LogicalDirectory(_))
        ));
        let ctx = crate::decide::StepContext {
            harness: "opencode".into(),
            root: root.to_str().unwrap().into(),
            step: "build".into(),
            may_write: vec!["src/**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        let result = crate::decide::decide(
            &ctx,
            "bash",
            &serde_json::json!({"command": format!("cd '{cwd}' && cp -P a/b/up up")}),
        );
        match result {
            crate::decide::Decision::Deny { reason, next } => {
                assert!(reason.contains("logical cd folder"), "{reason}");
                assert!(
                    !reason.to_ascii_lowercase().contains("spell the cd folder"),
                    "{reason}"
                );
                assert!(
                    next.contains("Spell the cd folder from the repository root."),
                    "{next}"
                );
            }
            _ => panic!("must deny unplaced logical folder: {result:?}"),
        }
        let result = crate::decide::decide(
            &ctx,
            "bash",
            &serde_json::json!({"command": format!(
                "cd '{cwd}' && cp -r '{}/src/a' '{}/src/new'", ctx.root, ctx.root
            )}),
        );
        assert_eq!(result, crate::decide::Decision::Allow);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_restore_places_are_not_reported_as_link_commands() {
        let mut input = serde_json::json!({"fixture": {
            "dirs": ["repo/src"],
            "symlinks": [{"path": "repo/src/loop", "target": "loop"}]
        }});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let ctx = crate::decide::StepContext {
            harness: "opencode".into(),
            root: root.to_str().unwrap().into(),
            step: "build".into(),
            may_write: vec!["src/**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in ["git restore src/loop/file", "git checkout -- src/loop/file"] {
            let result =
                crate::decide::decide(&ctx, "bash", &serde_json::json!({"command": command}));
            match result {
                crate::decide::Decision::Deny { reason, next } => {
                    assert!(reason.contains("Cannot resolve"), "{reason}");
                    assert!(!reason.contains("link command"), "{reason}");
                    assert!(next.contains("fix the symlink"), "{next}");
                }
                _ => panic!("must deny {command}: {result:?}"),
            }
        }
    }

    #[test]
    fn uncovered_root_restore_glob_names_the_repository_root() {
        let ctx = crate::decide::StepContext {
            harness: "opencode".into(),
            root: "/work/repo".into(),
            step: "build".into(),
            may_write: vec!["*.rs".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        let result = crate::decide::decide(
            &ctx,
            "bash",
            &serde_json::json!({"command": "git restore '*.rs'"}),
        );
        match result {
            crate::decide::Decision::Deny { reason, .. } => {
                assert!(reason.contains("the repository root"), "{reason}");
                assert!(!reason.contains("``"), "{reason}");
            }
            _ => panic!("must deny root restore: {result:?}"),
        }
    }

    #[test]
    fn restore_globs_require_coverage_for_literal_folder_descendants_too() {
        for (pathspec, may_write, allowed) in [
            ("src/*.rs", "src/**/*.rs", false),
            ("src/**.rs", "src/**/*.rs", false),
            ("src/**/*.rs", "src/**/*.rs", false),
            ("*.rs", "**/*.rs", false),
            ("src/*.rs", "src/**", true),
            ("*.rs", "**", true),
            ("src/*.rs", "src/*.rs", false),
            ("src/*.rs", "src/**/*.txt", false),
            ("src/*.rs", "other/**/*.rs", false),
            ("src/a*.rs", "src/**/*.rs", false),
            ("src/*/a.rs", "src/**/*.rs", false),
            ("src/**/a*.rs", "src/**/*.rs", false),
            ("src/*?.rs", "src/**/*.rs", false),
        ] {
            let ctx = crate::decide::StepContext {
                harness: "opencode".into(),
                root: "/work/repo".into(),
                step: "build".into(),
                may_write: vec![may_write.into()],
                frozen: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            let result = crate::decide::decide(
                &ctx,
                "bash",
                &serde_json::json!({"command": format!("git restore '{pathspec}'")}),
            );
            assert_eq!(
                result == crate::decide::Decision::Allow,
                allowed,
                "{pathspec}, {may_write}: {result:?}"
            );
        }
    }

    #[test]
    fn mklink_backslashes_put_symbolic_targets_beside_the_link() {
        let line = read(r#"mklink /D "src\l" "..\docs""#, None).unwrap();
        let place = &line.commands[0].links[0].places[0];
        assert_eq!(place.path, target("src/l", &None));
        assert_eq!(place.target, target("../docs", &Some("src".into())));
        let line = read(r#"mklink /J "src\l" "..\docs""#, None).unwrap();
        assert_eq!(
            line.commands[0].links[0].places[0].target,
            target("../docs", &None)
        );
    }

    #[test]
    fn restore_glob_places_require_full_subtree_coverage() {
        for command in ["git restore 'src/*.rs'", "git checkout main -- 'src/*.rs'"] {
            let line = read(command, Some("work")).unwrap();
            assert_eq!(
                line.commands[0].restored,
                vec![target("src", &Some("work".into()))]
            );
            let ctx = crate::decide::StepContext {
                harness: "opencode".into(),
                root: "/work/repo".into(),
                step: "build".into(),
                may_write: vec!["src/*.rs".into()],
                frozen: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            let result =
                crate::decide::decide(&ctx, "bash", &serde_json::json!({"command": command}));
            match result {
                crate::decide::Decision::Deny { reason, next } => {
                    assert!(reason.contains("outside step"), "{reason}");
                    assert!(next.contains("restore single paths"), "{next}");
                }
                _ => panic!("must deny {command}: {result:?}"),
            }
        }
    }

    #[test]
    fn recursive_removal_places_keep_options_and_git_pathspecs() {
        for command in [
            "rm -r tests",
            "rm -rf tests",
            "rm -fR tests",
            "rm --rec tests",
            "rm tests -r",
            "git rm -r tests",
            "git rm 'tests/*'",
        ] {
            let line = read(command, Some("src")).unwrap();
            assert_eq!(
                line.commands[0].removed,
                vec![target("tests", &Some("src".into()))],
                "{command}"
            );
        }
        let line = read("cd src && git rm -r ':/'", None).unwrap();
        assert_eq!(line.commands[1].removed, vec![target(".", &None)]);
        for command in ["rm -d tests", "rm -f tests", "rm -- -r", "git rm tests"] {
            assert!(
                read(command, None).unwrap().commands[0].removed.is_empty(),
                "{command}"
            );
        }
    }

    fn transfer(command: &str) -> TransferOperands {
        let commands = split_commands(tokenise(command).unwrap()).unwrap();
        let words = &commands[0].words;
        transfer_operands(words, &program_targets(words, None).unwrap())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn transfer_options_choose_whether_links_are_kept() {
        for (options, expected) in [
            ("", false),
            ("-P", true),
            ("-d", true),
            ("-a", true),
            ("-R", true),
            ("-r", true),
            ("-H", true),
            ("-l", true),
            ("--link", true),
            ("-lP", true),
            ("-lR", true),
            ("-lL", true),
            ("-lRL", true),
            ("-lPL", true),
            ("-lH", true),
            ("-Ll", true),
            ("--link --dereference", true),
            ("--dereference --link", true),
            ("--link --no-dereference", true),
            ("--no-dereference", true),
            ("--archive", true),
            ("--recursive", true),
            ("-RL", false),
            ("-PL", false),
            ("-LP", true),
            ("-LH", true),
            ("-HL", false),
            ("-L -R", false),
            ("-L -a", true),
            ("-a --dereference", false),
            ("--dereference --no-dereference", true),
            ("--mystery -L", true),
            ("-S L", false),
        ] {
            assert_eq!(
                transfer(&format!("cp {options} a b")).keeps_links,
                expected,
                "{options}"
            );
        }
        for command in ["mv a b", "git mv a b", "mv --mystery a b"] {
            assert!(transfer(command).keeps_links, "{command}");
        }
        assert!(!transfer("install a b").keeps_links);
    }

    #[test]
    fn transfer_places_include_file_and_folder_forms() {
        for (command, expected) in [
            ("cp -P a b", vec!["b", "b/a"]),
            ("cp -P a dir/", vec!["dir/a"]),
            ("cp -Pt dir a", vec!["dir/a"]),
            ("mv --target-directory=dir a", vec!["dir/a"]),
            ("cp -PT a b", vec!["b"]),
            ("cp -P a other dir", vec!["dir/a"]),
        ] {
            assert_eq!(transfer(command).places("a"), expected, "{command}");
        }
    }

    #[test]
    fn restored_places_keep_cd_and_pathspec_folders() {
        let line = read("cd src && git restore t 'deep/*/a.rs'", None).unwrap();
        assert_eq!(
            line.commands[1].restored,
            vec![
                target("t", &Some("src".into())),
                target("deep", &Some("src".into()))
            ]
        );
        assert!(!line.commands[1].restores_worktree);
    }

    #[test]
    fn checkout_branch_forms_record_the_whole_worktree_not_the_cwd() {
        for command in [
            "git checkout -b x main",
            "git checkout -B x main",
            "git checkout --orphan x main",
            "git checkout --detach R",
            "git checkout main",
            "git restore ':top:src/a.rs'",
        ] {
            let line = read(&format!("cd src && {command}"), None).unwrap();
            assert!(line.commands[1].restores_worktree, "{command}");
        }
        let line = read("git checkout -b x", None).unwrap();
        assert!(line.targets().is_empty());
        assert!(line.commands[0].restored.is_empty());
        assert!(!line.commands[0].restores_worktree);
        let line = read("git checkout main", None).unwrap();
        assert_eq!(line.commands[0].restored, vec![target("main", &None)]);
        let line = read("git checkout R -- a", None).unwrap();
        assert_eq!(line.commands[0].restored, vec![target("a", &None)]);
        assert!(!line.commands[0].restores_worktree);
    }

    #[test]
    fn checkout_without_pathspecs_covers_the_worktree_unless_only_creating_a_branch() {
        for command in [
            "git checkout",
            "git checkout -f",
            "git checkout --force",
            "git checkout -f --",
            "git checkout -fq",
            "git checkout main --",
            "git checkout -f main --",
            "git checkout --no-overlay main --",
        ] {
            let line = read(command, Some("src")).unwrap();
            assert!(line.commands[0].restores_worktree, "{command}");
            assert!(line.commands[0].restored.is_empty(), "{command}");
        }
        for command in [
            "git checkout -b feat",
            "git checkout -B feat",
            "git checkout --orphan feat",
            "git checkout --detach",
        ] {
            let line = read(command, Some("src")).unwrap();
            assert!(!line.commands[0].restores_worktree, "{command}");
        }
    }

    #[test]
    fn forced_branch_only_checkouts_restore_the_whole_worktree() {
        for args in [
            "-f -b feat",
            "-fb feat",
            "-bfeat -f",
            "--force -b feat",
            "--for --det",
            "-f --detach",
            "-fd",
            "-f --orphan z",
            "-B x -f",
            "-b feat -f --",
        ] {
            let command = format!("cd src && git checkout {args}");
            let line = read(&command, None).unwrap();
            assert!(line.commands[1].restores_worktree, "{command}");
            assert!(line.commands[1].restored.is_empty(), "{command}");
        }
    }

    #[test]
    fn branch_option_values_and_negated_force_do_not_force_checkout() {
        for args in [
            "-b y1",
            "-m -b y1",
            "-bfeat",
            "-bf",
            "-Bf",
            "--orphan f",
            "--no-force -b y1",
            "-f --no-force -b y1",
            "--no-for --det",
        ] {
            let command = format!("git checkout {args}");
            let line = read(&command, Some("src")).unwrap();
            assert!(!line.commands[0].restores_worktree, "{command}");
        }
    }

    #[test]
    fn pathless_restore_only_covers_the_worktree_in_patch_mode() {
        for args in ["-p", "--patch", "--patc -s main", "-qp", "-p --"] {
            let command = format!("cd src && git restore {args}");
            let line = read(&command, None).unwrap();
            assert!(line.commands[1].restores_worktree, "{command}");
            assert!(line.commands[1].restored.is_empty(), "{command}");
        }
        for args in [
            "",
            "--worktree",
            "--no-patch",
            "-p --no-patch",
            "-s patch",
            "-sp",
        ] {
            let command = format!("git restore {args}");
            let line = read(&command, Some("src")).unwrap();
            assert!(!line.commands[0].restores_worktree, "{command}");
        }
        let line = read("git restore -p src/a.rs", None).unwrap();
        assert!(!line.commands[0].restores_worktree);
        assert_eq!(line.commands[0].restored, vec![target("src/a.rs", &None)]);
    }

    #[test]
    fn backslash_pathspec_places_start_before_the_escape() {
        for (command, place) in [
            (r"git restore -s main 'src\/t'", "."),
            (r"git checkout main 'sr\c/t'", "."),
            (r"git checkout main -- 'sr\c/t'", "."),
            (r"git restore 'src/t\?/a.rs'", "src"),
        ] {
            let line = read(command, Some("src")).unwrap();
            assert!(
                line.commands[0]
                    .restored
                    .contains(&target(place, &Some("src".into()))),
                "{command}: {:?}",
                line.commands[0].restored
            );
        }
    }

    #[test]
    fn shell_records_carried_operands_without_disk_access_on_all_hosts() {
        let line = read("cp -P a b", Some("src")).unwrap();
        let carried = &line.commands[0].carried;
        assert_eq!(carried.len(), 1);
        assert_eq!(carried[0].source, target("a", &Some("src".into())));
        assert_eq!(
            carried[0].places,
            vec![
                target("b", &Some("src".into())),
                target("b/a", &Some("src".into()))
            ]
        );
    }

    #[test]
    fn hard_link_copies_record_carried_operands_without_disk_access() {
        for command in ["cp -l a b", "cp --link a b", "cp -lP a b", "cp -lR a b"] {
            let line = read(command, Some("src")).unwrap();
            let carried = &line.commands[0].carried;
            assert_eq!(carried.len(), 1, "{command}");
            assert_eq!(carried[0].source, target("a", &Some("src".into())));
            assert_eq!(
                carried[0].places,
                vec![
                    target("b", &Some("src".into())),
                    target("b/a", &Some("src".into()))
                ]
            );
        }
        assert_eq!(
            read("cp -lL a b", None).unwrap().commands[0].carried.len(),
            1
        );
    }

    #[test]
    fn ln_hard_links_record_carried_operands_without_disk_access() {
        for (command, expected) in [
            ("ln a b", vec!["b", "b/a"]),
            ("ln -P a b", vec!["b", "b/a"]),
            ("ln -L a b", vec!["b", "b/a"]),
            ("ln --physical a b", vec!["b", "b/a"]),
            ("ln --logical a b", vec!["b", "b/a"]),
            ("link a b", vec!["b"]),
            ("mklink /H b a", vec!["b"]),
            ("ln -t d a", vec!["d/a"]),
            ("ln a d/", vec!["d/a"]),
            ("ln -T a b", vec!["b"]),
        ] {
            let cwd = Some("src".into());
            let line = read(command, cwd.as_deref()).unwrap();
            let carried = &line.commands[0].carried;
            assert_eq!(carried.len(), 1, "{command}");
            assert_eq!(carried[0].source, target("a", &cwd), "{command}");
            assert_eq!(
                carried[0].places,
                expected
                    .iter()
                    .map(|raw| target(raw, &cwd))
                    .collect::<Vec<_>>(),
                "{command}"
            );
        }
        let line = read("ln a other d/", None).unwrap();
        assert_eq!(line.commands[0].carried.len(), 2);
        for (carried, source) in line.commands[0].carried.iter().zip(["a", "other"]) {
            assert_eq!(carried.source, target(source, &None));
            assert_eq!(carried.places, vec![target(&format!("d/{source}"), &None)]);
        }
        for command in ["ln -s a b", "mklink /J b a"] {
            assert!(
                read(command, None).unwrap().commands[0].carried.is_empty(),
                "{command}"
            );
        }
    }

    #[test]
    fn parents_places_keep_the_source_path_instead_of_its_basename() {
        for source in ["src/a/up", "./src/a/up", "././src/a/up"] {
            let command = format!("cp --parents -P {source} src/z");
            assert_eq!(
                transfer(&command).places(source),
                vec!["src/z/src/a/up"],
                "{command}"
            );
        }
    }

    #[test]
    fn recursive_transfers_record_subtrees_without_reading_disk() {
        for (command, expected) in [
            ("cp -r src/a/. tests/unit/", vec!["tests/unit"]),
            ("cp -r src/a/. tests/unit", vec!["tests/unit"]),
            ("cp -rT src/a tests/unit/", vec!["tests/unit"]),
            ("cp -rT src/a tests/unit", vec!["tests/unit"]),
            ("cp -rt tests/unit src/a/.", vec!["tests/unit"]),
            (
                "cp -R -t tests/unit src/a/",
                vec!["tests/unit/a", "tests/unit"],
            ),
            ("cp src/a/. -r tests/unit", vec!["tests/unit"]),
            ("cp -r -- src/a/. tests/unit", vec!["tests/unit"]),
            (
                "cp -r src/b src/a/. tests/unit/",
                vec!["tests/unit/b", "tests/unit"],
            ),
            ("cp -a src/a/. tests/unit", vec!["tests/unit"]),
            (
                "cp --archive src/a tests/unit",
                vec!["tests/unit", "tests/unit/a"],
            ),
            (
                "cp --recursive src/a tests/unit/",
                vec!["tests/unit", "tests/unit/a"],
            ),
            ("cp -rl src/a/. tests/unit", vec!["tests/unit"]),
            ("cp -rs src/a/. tests/unit", vec!["tests/unit"]),
            ("cp -rlT src/a tests/unit/", vec!["tests/unit"]),
            ("cp -rl -t tests/unit src/a/.", vec!["tests/unit"]),
            (
                "cp -r --parents ./src/a/. tests/unit",
                vec!["tests/unit/src/a"],
            ),
            (
                "cp -r src/a src/b tests/unit",
                vec!["tests/unit/a", "tests/unit/b"],
            ),
            ("cp -rt tests/unit src/a/..", vec!["tests"]),
            ("mv -T src/a tests/unit", vec!["tests/unit", "src/a"]),
            ("mv src/a src/b", vec!["src/b", "src/b/a", "src/a"]),
            ("git mv src/a src/b", vec!["src/b", "src/b/a", "src/a"]),
            (
                "mv src/a src/b tests/unit/",
                vec!["tests/unit/a", "tests/unit/b", "src/a", "src/b"],
            ),
            ("cp --mystery src/a tests/unit", vec!["src/a", "tests/unit"]),
            (
                "mv --mystery=tests/unit src/a src/b",
                vec!["src/a", "src/b", "tests/unit"],
            ),
            ("cp src/a src/b", vec![]),
            ("cp -P src/a src/b", vec![]),
            ("cp -l src/a src/b", vec![]),
            ("install src/a src/b", vec![]),
            ("install --mystery src/a src/b", vec![]),
        ] {
            let line = read(command, None).unwrap_or_else(|why| panic!("{command}: {why}"));
            // Text normalisation is host-independent and does not read disk.
            let mut actual = Vec::new();
            for path in &line.commands[0].subtrees {
                let path =
                    crate::normalise::normalise("/repo", path.cwd.as_deref(), &path.raw).unwrap();
                if !actual.contains(&path) {
                    actual.push(path);
                }
            }
            assert_eq!(actual, expected, "{command}");
        }
    }

    #[test]
    fn subtree_targets_keep_working_directories_but_stay_out_of_public_targets() {
        let line = read("cd src && cp -r a b", None).unwrap();
        assert_eq!(
            line.targets(),
            vec![
                target("a", &Some("src".into())),
                target("b", &Some("src".into()))
            ]
        );
        assert_eq!(
            line.commands[1].subtrees,
            vec![
                target("b", &Some("src".into())),
                target("b/a", &Some("src".into()))
            ]
        );
        let line = read("cd src; cp -r a b", None).unwrap();
        assert_eq!(line.commands[1].subtrees.len(), 4);
    }

    #[test]
    fn no_directory_accepts_one_source_with_a_slash_destination_only() {
        assert!(!transfer("cp -rT src/a tests/unit/").folder);
        for command in [
            "cp -rT src/a src/b tests/unit/",
            "cp -rT -t tests/unit src/a",
        ] {
            assert!(read(command, None).is_err(), "{command}");
        }
    }

    #[test]
    fn real_file_transfers_have_plain_destinations_and_no_subtrees() {
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src/a", "repo/src/b", "repo/src/folder.rs"],
                "files": ["repo/src/file.rs", "repo/src/a/x"]
            }
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        for (command, source, destination) in [
            ("mv src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("git mv src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("cp -r src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("mv src/file.rs src/b/", "src/file.rs", "src/b/file.rs"),
            ("mv -t src/b src/file.rs", "src/file.rs", "src/b/file.rs"),
            ("mv -T src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("mv src/a/x src/b/y", "src/a/x", "src/b/y"),
            ("mv src/missing src/new.rs", "src/missing", "src/new.rs"),
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            assert!(
                line.commands[0].subtrees.is_empty(),
                "{command}: {:?}",
                line.commands[0]
            );
            assert_eq!(
                line.commands[0].targets,
                vec![target(source, &None), target(destination, &None)],
                "{command}"
            );
        }
        for command in [
            "mv src/a src/c",
            "mv src/folder.rs src/new.rs",
            "mv src/missing/ src/new.rs",
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            assert!(!line.commands[0].subtrees.is_empty(), "{command}");
        }
        let line = read_checked("mv file.rs new.rs", Some("src"), Some(root)).unwrap();
        assert!(line.commands[0].subtrees.is_empty());
        assert!(
            line.commands[0]
                .targets
                .iter()
                .all(|path| path.cwd.as_deref() == Some("src"))
        );
    }

    #[test]
    fn plain_file_copies_check_the_entry_inside_a_destination_folder() {
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src/b"],
                "files": ["repo/src/file.rs", "repo/src/existing.rs"]
            }
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        for (command, destinations) in [
            ("cp src/file.rs src/b", vec!["src/b", "src/b/file.rs"]),
            ("cp src/file.rs src/new.rs", vec!["src/new.rs"]),
            ("cp src/file.rs src/existing.rs", vec!["src/existing.rs"]),
            ("cp -T src/file.rs src/b", vec!["src/b"]),
            ("cp --no-target-directory src/file.rs src/b", vec!["src/b"]),
            (
                "mkdir -p src/m && cp src/file.rs src/m",
                vec!["src/m", "src/m/file.rs"],
            ),
            (
                "true && cp src/file.rs src/existing.rs",
                vec!["src/existing.rs"],
            ),
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            let writes = line.commands.last().unwrap();
            let mut actual = writes.targets.clone();
            actual.dedup();
            let expected: Vec<_> = std::iter::once("src/file.rs")
                .chain(destinations)
                .map(|raw| target(raw, &None))
                .collect();
            assert_eq!(actual, expected, "{command}");
            assert!(writes.subtrees.is_empty(), "{command}");
        }
    }

    #[test]
    fn plain_file_copies_without_a_real_root_keep_plain_targets() {
        for root in [None, Some("/missing-copy-repository")] {
            for command in ["cp a b", "true && cp a b"] {
                let line = read_checked(command, None, root).unwrap();
                assert_eq!(
                    line.commands.last().unwrap().targets,
                    vec![target("a", &None), target("b", &None)],
                    "{command}: {root:?}"
                );
            }
        }
    }

    #[test]
    fn target_folder_options_after_a_source_keep_conservative_operands() {
        for program in ["cp", "mv"] {
            for option in [
                "-T",
                "-fT",
                "--no-target-directory",
                "--no-target-dir",
                "-t tests/x",
                "-fttests/x",
                "--target-directory=tests/x",
                "--target-dir=tests/x",
            ] {
                let command = format!("{program} src/a/fee_test.rs {option} tests/unit");
                let transfer = transfer(&command);
                assert!(transfer.destination.is_empty(), "{command}");
                assert!(
                    transfer.sources.iter().any(|path| path == "tests/unit"),
                    "{command}"
                );
                assert!(transfer.recursive, "{command}");
            }
        }
    }

    #[test]
    fn target_folder_letters_in_option_values_do_not_make_transfers_uncertain() {
        for command in [
            "cp -ST src/a/other.rs tests/unit",
            "cp -St src/a/other.rs tests/unit",
            "cp -S -T src/a/other.rs tests/unit",
            "cp --suffix=-T src/a/other.rs tests/unit",
            "cp --suffix -t src/a/other.rs tests/unit",
            "mv -ST src/a/other.rs tests/unit",
            "git mv src/a/other.rs -f tests/unit",
        ] {
            assert_eq!(transfer(command).destination, "tests/unit", "{command}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_copy_destination_does_not_claim_to_be_a_link_command() {
        use std::os::unix::fs::PermissionsExt;
        struct RestorePermissions(std::path::PathBuf, std::fs::Permissions);
        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
            }
        }
        if adlc_conformance::test_env::skip_when_permissions_are_ignored(
            "an_unreadable_copy_destination_does_not_claim_to_be_a_link_command",
        ) {
            return;
        }
        let mut input = serde_json::json!({
            "id": "unreadable-copy-destination",
            "fixture": {
                "dirs": ["repo/src/a", "repo/tests/locked/unit"],
                "files": ["repo/src/a/fee_test.rs"]
            },
            "context": {
                "harness": "opencode", "step": "build", "root": "",
                "mayWrite": ["src/**", "tests/**"],
                "frozen": [], "harnessOwned": []
            },
            "request": {"tool": "bash", "args": {
                "command": "cp src/a/fee_test.rs tests/locked/unit"
            }}
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        input["context"]["root"] = serde_json::json!(root.to_str().unwrap());
        let locked = root.join("tests/locked");
        let permissions = std::fs::metadata(&locked).unwrap().permissions();
        let _restore = RestorePermissions(locked.clone(), permissions);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let reply = crate::conformance::tool_before_reply(&input);
        assert_eq!(reply["decision"], "deny", "{reply}");
        let reason = reply["reason"].as_str().unwrap();
        assert!(reason.contains("tests/locked"), "{reply}");
        assert!(!reason.contains("link command"), "{reply}");
        assert!(!reply["next"].as_str().unwrap().is_empty(), "{reply}");
    }

    #[test]
    fn late_dash_words_are_possible_transfer_operands() {
        for program in ["cp", "mv"] {
            for word in ["-T", "-v", "-f", "--no-target-directory", "--", "-ST"] {
                let command = format!("{program} src/a/other.rs src/a/fee_test.rs {word}");
                let transfer = transfer(&command);
                assert_eq!(
                    transfer.bsd_operands,
                    vec!["src/a/other.rs", "src/a/fee_test.rs", word],
                    "{command}"
                );
                let line = read(&command, None).unwrap();
                assert!(
                    line.commands[0].sources.iter().any(|path| path.raw == word),
                    "{command}"
                );
                assert!(
                    line.commands[0]
                        .bsd_subtrees
                        .iter()
                        .any(|path| path.raw == word),
                    "{command}"
                );
            }
        }
        for command in [
            "cp src/a/other.rs -S -T tests/unit",
            "cp src/a/other.rs --suffix -T tests/unit",
            "cp -S -T src/a/other.rs -v",
        ] {
            let transfer = transfer(command);
            let operand = if command.ends_with("-v") { "-v" } else { "-T" };
            assert!(
                transfer.bsd_operands.iter().any(|path| path == operand),
                "{command}"
            );
            if command.starts_with("cp -S") {
                assert!(
                    !transfer.bsd_operands.iter().any(|path| path == "-T"),
                    "{command}"
                );
            }
        }
    }

    #[test]
    fn only_missing_sources_need_conservative_checks_after_an_earlier_command() {
        let mut input = serde_json::json!({
            "fixture": {"dirs": ["repo/src"], "files": ["repo/src/file.rs"]}
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        for (command, has_subtrees) in [
            ("mv src/missing src/new", false),
            ("true && mv src/missing src/new", true),
            ("true; cp -r src/missing src/new", true),
            ("true && mv src/file.rs src/new.rs", false),
            ("true; cp -r src/file.rs src/new.rs", false),
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            assert_eq!(
                !line.commands.last().unwrap().subtrees.is_empty(),
                has_subtrees,
                "{command}"
            );
        }
    }
}
