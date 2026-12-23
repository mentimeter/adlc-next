//! The shape of a path-rule fixture: the folders, files and links that a
//! tool-before vector builds in a scratch folder before it runs.
//!
//! [`check_vector`](crate::check_vector) checks each vector with [`check_path_fixture`], and
//! the conformance fixture helpers check each fixture again before they write one. This module
//! uses no other module of the crate, so a change to the vector shapes does not change the
//! fixture helpers.

use serde_json::Value;

/// The type a fixture field must have. Errors show its name.
#[derive(Debug, Clone, Copy)]
enum Ty {
    StrList,
    List,
    NonEmptyStr,
}

/// Checks that `value` is an object with only the named fields, each of its
/// type. A field is `(name, type, required)`. The errors read as the ones of
/// the vector shape checks.
fn check_fields(value: &Value, fields: &[(&str, Ty, bool)], what: &str) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err(format!("{what} must be an object"));
    };
    for key in object.keys() {
        if !fields.iter().any(|(name, ..)| name == key) {
            let known: Vec<_> = fields.iter().map(|(name, ..)| *name).collect();
            return Err(format!(
                "{what}: unknown field {key:?}; known fields: {}",
                known.join(", ")
            ));
        }
    }
    for &(name, ty, required) in fields {
        let Some(value) = object.get(name) else {
            if required {
                return Err(format!("{what}: missing field {name:?}"));
            }
            continue;
        };
        let ok = match ty {
            Ty::StrList => value
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string)),
            Ty::List => value.is_array(),
            Ty::NonEmptyStr => value.as_str().is_some_and(|s| !s.is_empty()),
        };
        if !ok {
            return Err(format!("{what}.{name}: must be {ty:?}, not {value}"));
        }
    }
    Ok(())
}

/// Fixture entries stay inside scratch; link targets start at the link's parent.
pub fn check_path_fixture(fixture: &Value) -> Result<(), String> {
    check_fields(
        fixture,
        &[
            ("dirs", Ty::StrList, false),
            ("files", Ty::StrList, false),
            ("symlinks", Ty::List, false),
        ],
        "fixture",
    )?;
    let name = |value: &Value| -> Result<(), String> {
        let text = value.as_str().unwrap_or("");
        if text.is_empty()
            || text.contains(['\\', ':'])
            || text
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(format!(
                "fixture name {text:?} must be relative, with no empty, . or .. parts"
            ));
        }
        Ok(())
    };
    for key in ["dirs", "files"] {
        for entry in fixture[key].as_array().into_iter().flatten() {
            name(entry)?;
        }
    }
    for link in fixture["symlinks"].as_array().into_iter().flatten() {
        check_fields(
            link,
            &[
                ("path", Ty::NonEmptyStr, true),
                ("target", Ty::NonEmptyStr, true),
            ],
            "fixture.symlinks[]",
        )?;
        name(&link["path"])?;
        let path = link["path"].as_str().expect("checked link path");
        let target = link["target"].as_str().expect("checked link target");
        let mut parts: Vec<_> = path.split('/').collect();
        parts.pop();
        let target = if target == "{fixture}" {
            parts.clear();
            ""
        } else if let Some(rest) = target.strip_prefix("{fixture}/") {
            parts.clear();
            rest
        } else {
            target
        };
        if target.starts_with('/')
            || target.contains(['\\', ':', '\0'])
            || target.contains("{fixture}")
        {
            return Err(
                "fixture link target must be relative or start with {fixture}/; fix the target"
                    .into(),
            );
        }
        for part in target.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return Err(
                            "fixture link target leaves scratch; keep it inside {fixture}".into(),
                        );
                    }
                }
                name => parts.push(name),
            }
        }
    }
    let links: Vec<_> = fixture["symlinks"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    for link in &links {
        check_fixture_link_prefixes(link, &links)?;
    }
    Ok(())
}

/// Expand links before later `..` parts, as the file system does.
fn check_fixture_link_prefixes(link: &Value, links: &[&Value]) -> Result<(), String> {
    use std::collections::VecDeque;

    let mut pending: VecDeque<_> = link["path"].as_str().unwrap().split('/').collect();
    pending.pop_back();
    pending.extend(link["target"].as_str().unwrap().split('/'));
    let mut parts = Vec::new();
    let mut hops = 0;
    while let Some(part) = pending.pop_front() {
        match part {
            "{fixture}" => parts.clear(),
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(
                        "fixture link target leaves scratch; keep it inside {fixture}".into(),
                    );
                }
            }
            name => {
                parts.push(name);
                // Terminal cycles remain valid fixtures for path-rule denials.
                if pending.is_empty() {
                    continue;
                }
                let path = parts.join("/");
                if let Some(link) = links
                    .iter()
                    .find(|link| link["path"].as_str() == Some(&path))
                {
                    hops += 1;
                    if hops > 40 {
                        return Err(
                            "fixture link prefix needs more than 40 hops; fix the symlink chain"
                                .into(),
                        );
                    }
                    parts.pop();
                    for part in link["target"].as_str().unwrap().split('/').rev() {
                        pending.push_front(part);
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn path_fixtures_check_every_name_and_nested_field() {
        check_path_fixture(&json!({"dirs":["repo/src"],"files":["outside/x"],"symlinks":[{"path":"repo/src/out", "target":"outside/x"}]})).unwrap();
        for bad in [
            "",
            "/outside",
            "../outside",
            "repo/../x",
            "repo//x",
            "./repo",
            "C:/repo",
            "repo\\x",
        ] {
            for key in ["dirs", "files"] {
                assert!(check_path_fixture(&json!({key: [bad]})).is_err());
            }
            let fixture = json!({"symlinks":[{"path":bad,"target":"outside"}]});
            assert!(check_path_fixture(&fixture).is_err());
        }
        for bad in ["", "/outside", "C:/repo", "repo\\x"] {
            assert!(
                check_path_fixture(&json!({"symlinks":[{"path":"repo/link", "target":bad}]}))
                    .is_err()
            );
        }
        for fixture in [
            json!({"dir":[]}),
            json!({"dirs":3}),
            json!({"symlinks":[{"path":"a"}]}),
            json!({"symlinks":[{"path":"a","target":"b","extra":true}]}),
        ] {
            assert!(check_path_fixture(&fixture).is_err());
        }
    }

    #[test]
    fn fixture_link_targets_are_relative_to_the_link_parent() {
        for target in [
            "../../outside",
            "../outside",
            "repo/../x",
            "./repo",
            "{fixture}/outside",
        ] {
            check_path_fixture(&json!({"symlinks":[{"path":"repo/src/out", "target":target}]}))
                .unwrap();
        }
    }

    #[test]
    fn fixture_link_targets_cannot_escape_scratch() {
        for target in [
            "../../../outside",
            "{fixture}/../outside",
            "/outside",
            "{fixture}suffix/outside",
        ] {
            assert!(
                check_path_fixture(&json!({"symlinks":[{"path":"repo/src/out", "target":target}]}))
                    .is_err(),
                "{target}"
            );
        }
    }

    #[test]
    fn fixture_link_prefixes_cannot_hide_an_escape() {
        for symlinks in [
            json!([{"path":"a/b","target":".."},{"path":"c","target":"a/b/.."}]),
            json!([{"path":"c","target":"a/b/.."},{"path":"a/b","target":".."}]),
        ] {
            let error = check_path_fixture(&json!({"symlinks":symlinks})).unwrap_err();
            assert!(error.contains("leaves scratch"), "{error}");
        }
    }

    #[test]
    fn fixture_link_prefixes_can_stay_inside_scratch() {
        check_path_fixture(&json!({"symlinks":[
            {"path":"a/b","target":".."},
            {"path":"c","target":"a/b/inside/missing"}
        ]}))
        .unwrap();
    }

    #[test]
    fn fixture_link_prefix_expansion_has_a_hop_limit() {
        let error = check_path_fixture(&json!({"symlinks":[
            {"path":"a","target":"b"},
            {"path":"b","target":"a"},
            {"path":"c","target":"a/child"}
        ]}))
        .unwrap_err();
        assert!(error.contains("40"), "{error}");
    }
}
