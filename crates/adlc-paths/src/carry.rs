//! Read existing links without following them, then place their text anew.

use crate::shell::{Carried, Link, ReadError, has_drive, logical_cwd, make_link};
use std::{fs, io::ErrorKind, path::Path};

pub(crate) fn carried_links(
    root: &str,
    carried: &Carried,
    budget: &mut usize,
) -> Result<Vec<Link>, ReadError> {
    // Match resolve's text-only behaviour for other hosts and synthetic roots.
    if root.starts_with("\\\\") || has_drive(root) || fs::canonicalize(root).is_err() {
        return Ok(Vec::new());
    }
    let source = Path::new(root)
        .join(carried.source.cwd.as_deref().unwrap_or(""))
        .join(&carried.source.raw);
    let mut sources = vec![source];
    let logical = if Path::new(&carried.source.raw).is_absolute() {
        None
    } else {
        logical_cwd(root, carried.source.cwd.as_deref())?
    };
    if let Some(logical) = logical {
        let logical = Path::new(root).join(logical).join(&carried.source.raw);
        if !sources.contains(&logical) {
            sources.push(logical);
        }
    }
    let mut links = Vec::new();
    for source in sources {
        let mut pending = vec![source.clone()];
        spend(budget)?;
        while let Some(path) = pending.pop() {
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
                {
                    continue;
                }
                Err(error) => return Err(error.to_string().into()),
            };
            let suffix = path.strip_prefix(&source).expect("walk stays below source");
            let suffix = suffix.to_str().ok_or("a carried path is not UTF-8")?;
            if metadata.is_symlink() {
                let text = fs::read_link(&path).map_err(|error| error.to_string())?;
                let text = text.to_str().ok_or("a carried link target is not UTF-8")?;
                if let Some(first) = carried.places.first() {
                    let places = carried
                        .places
                        .iter()
                        .map(|place| {
                            if suffix.is_empty() {
                                place.raw.clone()
                            } else {
                                format!("{}/{suffix}", place.raw.trim_end_matches('/'))
                            }
                        })
                        .collect();
                    // make_link reads relative text from the new place's parent;
                    // resolve leaves an absolute target absolute. Each Carried is
                    // recorded for one cwd; file and folder forms are alternatives.
                    links.push(make_link(text, places, &first.cwd, true, false));
                }
            } else if metadata.is_dir() {
                for entry in fs::read_dir(&path).map_err(|error| error.to_string())? {
                    spend(budget)?;
                    pending.push(entry.map_err(|error| error.to_string())?.path());
                }
            }
        }
    }
    Ok(links)
}

fn spend(budget: &mut usize) -> Result<(), String> {
    *budget = budget.checked_sub(1).ok_or_else(|| {
        format!(
            "exceeds the link disk scan limit ({} entries)",
            crate::broad::MAX_DISK_WORK
        )
    })?;
    Ok(())
}
