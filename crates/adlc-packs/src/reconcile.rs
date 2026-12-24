//! Reconciling the proof files of a practice with its approved records (contract §11.2,
//! "Files and the inventory").
//!
//! The records say which proof files the run creates, updates and deletes. This module compares
//! that plan with the files that the run changed. With an inventory command, it also compares the
//! items that the repository itself lists on the run base and on the head tree. The comparison is
//! pure. [`changed_files`] and [`run_inventory`] read the repository.
use crate::{
    PackError,
    base_proof::{BaseExport, resolve_commit},
    changes, command,
    external::{Files, MEASURE_TIMEOUT_SECONDS},
    measure_run,
};
use adlc_paths::glob;
use serde_json::Value;
use std::{collections::BTreeMap, ffi::OsStr, path::Path, time::Duration};

/// The environment variables that the core sets for the inventory command.
pub const ENV_SIDE: &str = "ADLC_INVENTORY_SIDE";
pub const ENV_OUT: &str = "ADLC_INVENTORY_OUT";

const SCHEMA: &str = "adlc.inventory/1";
/// The most bytes of an inventory file, and the most items in it.
pub const MAX_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_ITEMS: usize = 20_000;
const RESULT_NAME: &str = "inventory.json";

/// One record of the plan, as the reconciliation reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub action: String,
    /// Empty when the record names only a path.
    pub target: String,
    pub path: Option<String>,
}

/// How a run changed a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Modified,
    Deleted,
}

impl Kind {
    fn past(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "changed",
            Self::Deleted => "deleted",
        }
    }
}

/// A file that differs between the run base and the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub path: String,
    pub kind: Kind,
}

/// One item of an inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub path: String,
    pub digest: String,
}

/// The most characters of an item's `id` and of its `path`.
pub const MAX_ID_CHARS: usize = 512;
pub const MAX_PATH_CHARS: usize = 512;

/// An item that breaks the item rules. The comparison skips it. It stops the check only when a
/// record names it (see [`invalid_items`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    /// The item's place in the file, from 1.
    pub number: usize,
    /// The `id` and the `path` as the file has them, when they are strings.
    pub id: Option<String>,
    pub path: Option<String>,
    /// The rule that the item breaks, such as `Item 3 needs an `id` of 1 to 512 characters`.
    pub reason: String,
}

/// What an inventory command listed: the valid items sorted by id, and the invalid items in
/// file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub items: Vec<Item>,
    pub invalid: Vec<Invalid>,
}

fn word_valid(text: &str, most: usize) -> bool {
    let count = text.chars().count();
    (1..=most).contains(&count)
        && !text
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '`' || c == '|')
}

fn digest_valid(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// One item of an inventory file, or the rule that it breaks.
fn parse_item(number: usize, entry: &Value) -> Result<Item, String> {
    let at = format!("Item {number}");
    let entry = entry
        .as_object()
        .ok_or_else(|| format!("{at} must be an object"))?;
    if let Some(key) = entry
        .keys()
        .find(|key| !["id", "path", "digest"].contains(&key.as_str()))
    {
        return Err(format!("{at} has the unknown key `{key}`"));
    }
    let field = |key: &str| entry.get(key).and_then(Value::as_str);
    let id = field("id")
        .filter(|id| word_valid(id, MAX_ID_CHARS))
        .ok_or_else(|| {
            format!(
                "{at} needs an `id` of 1 to {MAX_ID_CHARS} characters, with no space, no control character, no backtick and no `|`"
            )
        })?;
    let path = field("path")
        .filter(|path| {
            (1..=MAX_PATH_CHARS).contains(&path.chars().count())
                && !path.chars().any(char::is_control)
        })
        .ok_or_else(|| {
            format!("{at} (`{id}`) needs a `path` of 1 to {MAX_PATH_CHARS} characters")
        })?;
    let digest = field("digest")
        .filter(|digest| digest_valid(digest))
        .ok_or_else(|| {
            format!("{at} (`{id}`) needs a `digest` of `sha256:` and 64 lower-case hex digits")
        })?;
    Ok(Item {
        id: id.to_owned(),
        path: path.to_owned(),
        digest: digest.to_owned(),
    })
}

impl Inventory {
    /// Read the file that an inventory command wrote. A file that breaks a file rule is an
    /// error. An item that breaks an item rule goes to [`Inventory::invalid`].
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "The file is not UTF-8 text")?;
        let value: Value = serde_json::from_str(text)
            .map_err(|error| format!("The file is not valid JSON: {error}"))?;
        let object = value.as_object().ok_or("The file must be a JSON object")?;
        if let Some(key) = object
            .keys()
            .find(|key| !["schema", "items"].contains(&key.as_str()))
        {
            return Err(format!("The file has the unknown key `{key}`"));
        }
        if object.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
            return Err(format!("The file must have `\"schema\": \"{SCHEMA}\"`"));
        }
        let list = object
            .get("items")
            .and_then(Value::as_array)
            .ok_or("The file must have an `items` list")?;
        if list.len() > MAX_ITEMS {
            return Err(format!(
                "The file lists {} items. The limit is {MAX_ITEMS}",
                list.len()
            ));
        }
        let mut items: Vec<Item> = Vec::with_capacity(list.len());
        let mut invalid = Vec::new();
        for (index, entry) in list.iter().enumerate() {
            match parse_item(index + 1, entry) {
                Ok(item) => {
                    if items.iter().any(|done| done.id == item.id) {
                        return Err(format!("The id `{}` appears more than once", item.id));
                    }
                    items.push(item);
                }
                Err(reason) => {
                    let text =
                        |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
                    invalid.push(Invalid {
                        number: index + 1,
                        id: text("id"),
                        path: text("path"),
                        reason,
                    });
                }
            }
        }
        items.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Self { items, invalid })
    }

    fn get(&self, id: &str) -> Option<&Item> {
        self.items
            .binary_search_by(|item| item.id.as_str().cmp(id))
            .ok()
            .map(|index| &self.items[index])
    }
}

fn under(globs: &[String], path: &str) -> bool {
    globs.iter().any(|pattern| glob::matches(pattern, path))
}

/// The files that the plan must name: under `files.paths` and not under `files.registries`.
fn planned_file(files: &Files, path: &str) -> bool {
    under(&files.paths, path) && !under(&files.registries, path)
}

fn file_kind_for(action: &str) -> Option<Kind> {
    match action {
        "create" => Some(Kind::Added),
        "update" => Some(Kind::Modified),
        "delete" => Some(Kind::Deleted),
        _ => None,
    }
}

/// The problems that a plan has with the changed files, each naming the fix. Empty when the
/// records and the files agree. `inventories` is the pair of the base and the head inventory,
/// for a practice with `files.inventory`.
///
/// - Every changed, added or deleted file under `files.paths` is the `path` of a record.
///   A file under `files.registries` is free.
/// - Every `create`, `update` and `delete` record has its file added, changed or deleted.
/// - With inventories, every item that differs between the two is covered by a record that
///   names its id or its path, or by a path under `files.registries` on either side. Each
///   record with a target agrees with the items as the contract's table says, also for a registry
///   item. A path-only record takes no part in the inventory comparison.
pub fn reconcile(
    files: &Files,
    records: &[Record],
    changed: &[Changed],
    inventories: Option<(&Inventory, &Inventory)>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for file in changed {
        if planned_file(files, &file.path)
            && !records
                .iter()
                .any(|record| record.path.as_deref() == Some(file.path.as_str()))
        {
            problems.push(format!(
                "The run {} `{}`, and no approved record names it. Restore the file, or ask for a plan change.",
                file.kind.past(),
                file.path
            ));
        }
    }
    for record in records {
        let (Some(wanted), Some(path)) = (file_kind_for(&record.action), record.path.as_deref())
        else {
            continue;
        };
        let found = changed.iter().find(|file| file.path == path);
        match found {
            Some(file) if file.kind == wanted => {}
            Some(file) => problems.push(format!(
                "Record `{}` says `{}` for `{path}`, and the run {} it. Make the change that the record says, or ask for a plan change.",
                record.id,
                record.action,
                file.kind.past()
            )),
            None => problems.push(format!(
                "Record `{}` says `{}` for `{path}`, and the run did not change that file. Make the change, or ask for a plan change.",
                record.id, record.action
            )),
        }
    }
    if let Some((base, head)) = inventories {
        problems.extend(inventory_problems(files, records, base, head));
    }
    problems
}

fn inventory_problems(
    files: &Files,
    records: &[Record],
    base: &Inventory,
    head: &Inventory,
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut ids: Vec<&str> = base
        .items
        .iter()
        .chain(&head.items)
        .map(|item| item.id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let (before, after) = (base.get(id), head.get(id));
        let what = match (before, after) {
            (None, Some(_)) => "was added",
            (Some(_), None) => "was removed",
            (Some(before), Some(after)) if before != after => "changed",
            _ => continue,
        };
        // An item whose file is a registry on either side is free, as a changed registry is.
        // A record that names it still has to agree with it (the loop below).
        let in_registry = [before, after]
            .into_iter()
            .flatten()
            .any(|item| under(&files.registries, &item.path));
        let covered = in_registry
            || records.iter().any(|record| {
                !record.target.is_empty()
                    && (record.target == id
                        || record.path.as_deref().is_some_and(|path| {
                            before.is_some_and(|item| item.path == path)
                                || after.is_some_and(|item| item.path == path)
                        }))
            });
        if !covered {
            let path = after.or(before).map_or("", |item| item.path.as_str());
            problems.push(format!(
                "The inventory item `{id}` (`{path}`) {what}, and no approved record names its id or its file. Restore the item, or ask for a plan change."
            ));
        }
    }
    for record in records {
        if record.target.is_empty() {
            continue;
        }
        let (before, after) = (base.get(&record.target), head.get(&record.target));
        let target = &record.target;
        let id = &record.id;
        match record.action.as_str() {
            "create" => {
                if before.is_some() {
                    problems.push(format!(
                        "Record `{id}` creates `{target}`, and the run base already has an inventory item with that id. Use another id for the new item, or ask for a plan change."
                    ));
                }
                if after.is_none() {
                    problems.push(format!(
                        "Record `{id}` creates `{target}`, and the head inventory has no item with that id. Add the item, or ask for a plan change."
                    ));
                }
            }
            "update" => {
                if before.is_none() {
                    problems.push(format!(
                        "Record `{id}` updates `{target}`, and the run base has no inventory item with that id. Ask for a plan change."
                    ));
                } else if after.is_none() {
                    problems.push(format!(
                        "Record `{id}` updates `{target}`, and the head inventory has no item with that id. Restore the item, or ask for a plan change."
                    ));
                } else if before.map(|item| &item.digest) == after.map(|item| &item.digest) {
                    problems.push(format!(
                        "Record `{id}` updates `{target}`, and the item has the same digest on both sides. Change the item, or ask for a plan change."
                    ));
                }
            }
            "delete" => {
                if before.is_none() {
                    problems.push(format!(
                        "Record `{id}` deletes `{target}`, and the run base has no inventory item with that id. Ask for a plan change."
                    ));
                }
                if after.is_some() {
                    problems.push(format!(
                        "Record `{id}` deletes `{target}`, and the head inventory still has it. Remove the item, or ask for a plan change."
                    ));
                }
            }
            // The item is the same when both sides have it with the same digest. Its path does
            // not count: a registry can move a file and keep its content.
            "reuse"
                if (before.is_some() || after.is_some())
                    && before.map(|item| &item.digest) != after.map(|item| &item.digest) =>
            {
                problems.push(format!(
                    "Record `{id}` reuses `{target}`, and the run changed that item. Restore the item, or ask for a plan change."
                ));
            }
            _ => {}
        }
    }
    problems
}

/// An invalid inventory item of one side, and whether an approved record names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flagged<'a> {
    /// `base` or `head`.
    pub side: &'static str,
    pub item: &'a Invalid,
    pub named: bool,
}

/// The invalid items of both sides, base first. A record with a target names an item when its
/// `target` is the item's `id`, or its `path` is the item's `path`. A named item stops the check
/// with [`named_fault`]. Any other gives a [`warning`] and does not stop it.
pub fn invalid_items<'a>(
    records: &[Record],
    base: &'a Inventory,
    head: &'a Inventory,
) -> Vec<Flagged<'a>> {
    [("base", base), ("head", head)]
        .into_iter()
        .flat_map(|(side, inventory)| {
            inventory.invalid.iter().map(move |item| Flagged {
                side,
                item,
                named: records.iter().any(|record| {
                    !record.target.is_empty()
                        && (item.id.as_deref() == Some(record.target.as_str())
                            || (item.path.is_some() && item.path == record.path))
                }),
            })
        })
        .collect()
}

/// The refusal for an invalid item that a record names: the error of an invalid inventory file.
pub fn named_fault(command_line: &str, flagged: &Flagged<'_>) -> PackError {
    inventory_fault(
        command_line,
        &format!(
            "wrote no valid inventory on the {} side: {}",
            flagged.side, flagged.item.reason
        ),
    )
}

/// The warning for an invalid item that no record names. It names the side and the item.
pub fn warning(flagged: &Flagged<'_>) -> String {
    const MOST_CHARS: usize = 160;
    let item = &flagged.item;
    let name = match &item.id {
        Some(id) => {
            let shown: String = id.chars().take(MOST_CHARS).collect();
            let cut = if id.chars().count() > MOST_CHARS {
                "…"
            } else {
                ""
            };
            format!("`{}{cut}` (item {})", shown.escape_debug(), item.number)
        }
        None => format!("number {}", item.number),
    };
    format!(
        "The {} inventory item {name} is not valid, and no approved record names it, so the check skips it: {}.",
        flagged.side, item.reason
    )
}

fn inventory_fault(command_line: &str, what: &str) -> PackError {
    PackError::new(
        format!("The inventory command `{command_line}` {what}."),
        "Fix the command, or the proof files that it reads, then call done again. The command comes from the pack; ask the owner when the pack is at fault.",
    )
}

/// The files that differ between `base` and `head`, deletions included, sorted by path.
pub fn changed_files(top: &Path, base: &str, head: &str) -> Result<Vec<Changed>, PackError> {
    let out = changes::git(
        top,
        &[
            "diff",
            "--name-status",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            base,
            head,
            "--",
        ],
    )?;
    if !out.status.success() {
        return Err(PackError::new(
            format!("Git {}.", changes::git_stopped(&out)),
            "Fetch the run base's objects, then call done again.",
        ));
    }
    let mut parts = out
        .stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty());
    let mut files = BTreeMap::new();
    while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        let kind = match status.first() {
            Some(b'A') => Kind::Added,
            Some(b'D') => Kind::Deleted,
            _ => Kind::Modified,
        };
        files.insert(path.to_owned(), kind);
    }
    Ok(files
        .into_iter()
        .map(|(path, kind)| Changed { path, kind })
        .collect())
}

/// Run the inventory command of a practice on a plain export of the run base and on the head
/// tree at `top`. The command writes its inventory to the file in `ADLC_INVENTORY_OUT`.
///
/// A command that does not start, fails, does not write a valid file or changes a tracked file
/// is an error that names the command and the side.
pub fn run_inventory(
    top: &Path,
    base: &str,
    command_line: &str,
    pack_dir: &str,
) -> Result<(Inventory, Inventory), PackError> {
    let fault = |what: String| inventory_fault(command_line, &what);
    let base = resolve_commit(top, base)?;
    let head = resolve_commit(top, "HEAD")?;
    let export = BaseExport::new(top, &base, &head, &[]).map_err(|error| {
        PackError::new(
            format!(
                "The core could not export the run base for the inventory: {}",
                error.message
            ),
            error.next,
        )
    })?;
    // The command runs the run base's copy of the pack's own files on both sides.
    let names_pack = crate::pack_files::names_pack_path(command_line, pack_dir, top)
        .map_err(|reason| fault(format!("cannot run: {}", reason.trim_end_matches('.'))))?;
    let mut guard = None;
    let rewritten = if names_pack {
        let exported = export.folder("pack-files")?;
        let cannot =
            |reason: String| fault(format!("cannot run: {}", reason.trim_end_matches('.')));
        crate::pack_files::export(top, &base, pack_dir, &exported).map_err(cannot)?;
        guard = Some(crate::pack_files::Guarded::new(&exported).map_err(cannot)?);
        crate::pack_files::rewrite(command_line, pack_dir, &exported, top)
    } else {
        command_line.to_owned()
    };
    let command_line = rewritten.as_str();
    let timeout = Duration::from_secs(MEASURE_TIMEOUT_SECONDS);
    let mut both = Vec::new();
    for (side, dir) in [("base", export.path()), ("head", top.to_path_buf())] {
        if let Some(guard) = &guard {
            guard
                .verify()
                .map_err(|reason| fault(reason_text(&reason)))?;
        }
        let out = export.folder(&format!("inventory-{side}"))?;
        let file = out.join(RESULT_NAME);
        let env: Vec<(&str, &OsStr)> =
            vec![(ENV_SIDE, OsStr::new(side)), (ENV_OUT, file.as_os_str())];
        let limits = command::Limits {
            kind: command::Kind::Other,
            id: "inventory".into(),
            timeout,
            tail_bytes: 4096,
            log: None,

            git_config: Default::default(),
        };
        let ran = command::run_with_env(&dir, command_line, &limits, &env).map_err(|failed| {
            fault(format!(
                "did not start on the {side} side: {}",
                failed.message
            ))
        })?;
        if !ran.passed() {
            return Err(fault(format!(
                "{} on the {side} side",
                measure_run::exit_text(ran.exit, timeout)
            )));
        }
        let moved = if side == "head" {
            measure_run::tracked_changes(top)?
        } else {
            export.verify_tree(&[], false).is_err()
        };
        if moved {
            return Err(fault(format!("changed a tracked file on the {side} side")));
        }
        let bytes = read_file(&file).map_err(|reason| {
            fault(format!(
                "wrote no valid inventory on the {side} side: {reason}"
            ))
        })?;
        both.push(Inventory::parse(&bytes).map_err(|reason| {
            fault(format!(
                "wrote no valid inventory on the {side} side: {reason}"
            ))
        })?);
    }
    if let Some(guard) = &guard {
        guard
            .verify()
            .map_err(|reason| fault(reason_text(&reason)))?;
    }
    let head = both.pop().expect("two sides");
    let base = both.pop().expect("two sides");
    Ok((base, head))
}

fn reason_text(reason: &str) -> String {
    format!("cannot be trusted: {}", reason.trim_end_matches('.'))
}

fn read_file(file: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::symlink_metadata(file).map_err(|_| {
        format!("The command wrote no file. It must write {ENV_OUT}, a regular file of valid JSON")
    })?;
    if !meta.is_file() {
        return Err("The file is not a regular file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err(format!(
            "The file has {} bytes. The limit is {MAX_BYTES}",
            meta.len()
        ));
    }
    std::fs::read(file).map_err(|error| format!("The core could not read the file: {error}"))
}
