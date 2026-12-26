//! The `tests` reviewer's classification of changed test files whose branch tests pass on the
//! run base (contract §6, "`tests` reviewer: `passOnBaseFiles`").

use serde::{Deserialize, Serialize};

/// Why a changed test file passes on the run base. The reviewer assigns one class; the core
/// never assigns a class on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PassClass {
    /// The test guards behaviour that the change must keep.
    PreservesBehaviour,
    /// The test checks behaviour that already works on the base.
    BehaviourAlreadyOnBase,
    /// The test does not check the behaviour that it names.
    Weak,
    /// Another test covers the same behaviour.
    Duplicate,
    /// The test checks the wrong behaviour.
    Incorrect,
    /// The class is none of the others.
    Other,
}

impl PassClass {
    /// The serialized class name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreservesBehaviour => "preserves-behaviour",
            Self::BehaviourAlreadyOnBase => "behaviour-already-on-base",
            Self::Weak => "weak",
            Self::Duplicate => "duplicate",
            Self::Incorrect => "incorrect",
            Self::Other => "other",
        }
    }

    /// All classes, in a fixed order.
    pub const ALL: [Self; 6] = [
        Self::PreservesBehaviour,
        Self::BehaviourAlreadyOnBase,
        Self::Weak,
        Self::Duplicate,
        Self::Incorrect,
        Self::Other,
    ];
}

/// One changed test file whose branch tests pass on the run base, with the reviewer's class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassEntry {
    pub path: String,
    pub class: PassClass,
}

/// Validate the `passOnBaseClasses` of a `tests` reviewer answer against its packet. The
/// field is optional: an absent entry means the reviewer gave no class for that file.
pub fn validate_classes(
    entries: &mut [ClassEntry],
    expected: &[String],
    reviewer: &str,
) -> Result<(), String> {
    if reviewer != "tests" {
        if !entries.is_empty() {
            return Err("Only the `tests` reviewer reports `passOnBaseClasses`. Omit it.".into());
        }
        return Ok(());
    }
    if expected.is_empty() {
        if !entries.is_empty() {
            return Err(
                "This packet has no `passOnBaseFiles`, so `passOnBaseClasses` must be omitted."
                    .into(),
            );
        }
        return Ok(());
    }
    for entry in entries.iter_mut() {
        entry.path = entry.path.trim().to_owned();
        if !expected.iter().any(|path| path == &entry.path) {
            return Err(format!(
                "`passOnBaseClasses` names `{}`, which is not in `passOnBaseFiles`. Use only the listed paths.",
                entry.path
            ));
        }
    }
    for (index, entry) in entries.iter().enumerate() {
        if entries[..index]
            .iter()
            .any(|other| other.path == entry.path)
        {
            return Err(format!(
                "`passOnBaseClasses` lists `{}` more than once. Give one class for each file.",
                entry.path
            ));
        }
    }
    Ok(())
}
