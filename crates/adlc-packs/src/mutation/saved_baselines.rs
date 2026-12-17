//! The saved baselines of the one-off mutation reply (contract, "Mutation: saved baselines").
//! A later reply reuses a saved passing baseline only when every input of it is the same.
use super::*;

/// The file of the saved baselines, in the folder beside the repository.
const FILE: &str = "baselines.json";
/// The schema of that file. A file with another schema is never read.
const SCHEMA: &str = "adlc.one-off-baselines/1";

/// The digest of every input of the baselines of one reply: the core's version, the pack, the
/// selected test command, the changed files and lines, and the Git-visible files of `top`.
/// The pack and the changed lines choose each related command and its form. `None` when a
/// file cannot be read: then no baseline is saved or reused.
pub(crate) fn inputs(top: &Path, pack: &Pack, selected: &str, changed: &Value) -> Option<String> {
    let tree = switched::tree_digest(top, std::slice::from_ref(pack)).ok()?;
    let mut hash = Sha256::new();
    for part in [
        crate::binary_version(),
        pack.id.as_str(),
        selected,
        changed.to_string().as_str(),
        tree.as_str(),
    ] {
        switched::digest_part(&mut hash, part.as_bytes());
    }
    Some(adlc_evidence::lower_hex(&hash.finalize()))
}

/// The baselines that a later reply may reuse.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Saved {
    /// The time and the passed tests of the selected baseline.
    pub selected: Option<(Duration, Option<Vec<String>>)>,
    /// The passing related baselines, by command.
    pub related: serde_json::Map<String, Value>,
    /// Whether the baseline syntax check passed under the same inputs.
    pub syntax: bool,
}

/// The saved passing baselines for `inputs` and the `selected` command. A file that cannot be
/// read, has another schema or other inputs gives nothing. A record that failed, or lacks a
/// part, is left out.
pub(crate) fn load(state: &Path, inputs: &str, selected: &str) -> Saved {
    let Some(saved) = fs::read(state.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|saved| saved["schema"] == SCHEMA && saved["inputs"] == inputs)
    else {
        return Saved::default();
    };
    let record = &saved["selected"];
    let passed_tests = match &record["passedTests"] {
        Value::Null => Some(None),
        names => serde_json::from_value::<Vec<String>>(names.clone())
            .ok()
            .map(Some),
    };
    let selected = (record["passed"] == true && record["command"] == selected)
        .then_some(())
        .and(record["baselineMs"].as_u64())
        .zip(passed_tests)
        .map(|(ms, names)| (Duration::from_millis(ms), names));
    let related = saved["related"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(command, record)| related::passed(record, inputs, command))
        .map(|(command, record)| (command.clone(), record.clone()))
        .collect();
    // The inputs choose the mutants, so also the files of the baseline syntax check.
    let syntax = saved["syntax"]["passed"] == true;
    Saved {
        selected,
        related,
        syntax,
    }
}

/// Saves the passing baselines of a reply under `inputs`: the selected one when it ran or was
/// reused, the related ones, and the baseline syntax check when it passed or was reused. The
/// caller checks first that the baselines did not change the tree.
pub(crate) fn save(
    state: &Path,
    inputs: &str,
    command: &str,
    selected: Option<(Duration, Option<&[String]>)>,
    related: &serde_json::Map<String, Value>,
    syntax: bool,
) -> Result<(), PackError> {
    let related = related
        .iter()
        .filter(|(command, record)| related::passed(record, inputs, command))
        .map(|(command, record)| (command.clone(), record.clone()))
        .collect::<serde_json::Map<_, _>>();
    let value = json!({
        "schema": SCHEMA,
        "inputs": inputs,
        // A reply whose switched build decided every mutant saves no selected baseline.
        "selected": selected.map(|(took, passed)| json!({
            "command": command,
            "passed": true,
            "baselineMs": u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            "passedTests": passed,
        })),
        "related": related,
        // A reply with no mutant runs no syntax check, so it saves none.
        "syntax": syntax.then(|| json!({"passed": true})),
    });
    fs::create_dir_all(state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&state.join(FILE), format!("{value}\n").as_bytes()).map_err(|e| {
        error(format!(
            "Cannot save the baselines of the mutation reply: {e}."
        ))
    })
}
