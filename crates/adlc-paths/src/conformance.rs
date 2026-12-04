//! The replies of `adlc-next conformance glob` and `adlc-next conformance
//! tool-before`. The binary calls these once per input line.

use crate::decide::{
    Decision, StepContext, TestConfigRepair, decide_guarded, eval_boundary_at,
    eval_question_denial, own_agent_resume,
};
use crate::existing_tests::{ExistingTest, ExistingTests};
use crate::glob;
use crate::restore::PendingRestore;
use serde_json::{Map, Value, json};

/// A reply that says what is wrong with the input.
fn error_reply(id: &Value, message: String) -> Value {
    json!({"id": id, "error": message})
}

/// The id of the input, or the error reply to send when there is none.
fn id_of(input: &Value) -> Result<Value, Value> {
    let Some(object) = input.as_object() else {
        return Err(error_reply(
            &Value::Null,
            "the input must be a JSON object with an `id`".into(),
        ));
    };
    object
        .get("id")
        .cloned()
        .ok_or_else(|| error_reply(&Value::Null, "the input has no field `id`".into()))
}

/// The string under `key` in `object`, or a message that names the field.
fn string_field(object: &Map<String, Value>, key: &str, place: &str) -> Result<String, String> {
    match object.get(key) {
        None => Err(format!("missing field `{place}{key}`")),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!("field `{place}{key}` must be a string")),
    }
}

/// The list of strings under `key` in `object`.
fn list_field(object: &Map<String, Value>, key: &str, place: &str) -> Result<Vec<String>, String> {
    let wrong = || format!("field `{place}{key}` must be a list of strings");
    match object.get(key) {
        None => Err(format!("missing field `{place}{key}`")),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string).ok_or_else(wrong))
            .collect(),
        Some(_) => Err(wrong()),
    }
}

/// The object under `key` in `object`.
fn object_field<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, String> {
    match object.get(key) {
        None => Err(format!("missing field `{key}`")),
        Some(Value::Object(inner)) => Ok(inner),
        Some(_) => Err(format!("field `{key}` must be an object")),
    }
}

/// The optional `context.restore`: `{source, paths, add, commit}`.
fn pending_restore(context: &Map<String, Value>) -> Result<Option<PendingRestore>, String> {
    let place = "context.restore.";
    match context.get("restore") {
        None => Ok(None),
        Some(Value::Object(restore)) => Ok(Some(PendingRestore {
            source: string_field(restore, "source", place)?,
            paths: list_field(restore, "paths", place)?,
            add: list_field(restore, "add", place)?,
            commit: list_field(restore, "commit", place)?,
        })),
        Some(_) => Err("field `context.restore` must be an object".into()),
    }
}

/// The optional `context.existingTests`:
/// `{files: [{path, markers, text?, head?, current?, exact?}], reason, next, base?, plainRestore?}`.
fn existing_tests(context: &Map<String, Value>) -> Result<ExistingTests, String> {
    let place = "context.existingTests.";
    let tests = match context.get("existingTests") {
        None => return Ok(ExistingTests::default()),
        Some(Value::Object(tests)) => tests,
        Some(_) => return Err("field `context.existingTests` must be an object".into()),
    };
    let files = match tests.get("files") {
        Some(Value::Array(files)) => files,
        _ => return Err(format!("field `{place}files` must be a list of objects")),
    };
    let files = files
        .iter()
        .map(|file| {
            let place = "context.existingTests.files[].";
            let file = file.as_object().ok_or_else(|| {
                "field `context.existingTests.files[]` must be an object".to_string()
            })?;
            Ok(ExistingTest {
                path: string_field(file, "path", place)?,
                markers: list_field(file, "markers", place)?,
                text: optional_string(file, "text", place)?,
                head: optional_string(file, "head", place)?,
                current: optional_string(file, "current", place)?,
                exact: match file.get("exact") {
                    None => false,
                    Some(Value::Bool(exact)) => *exact,
                    Some(_) => return Err(format!("field `{place}exact` must be a boolean")),
                },
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(ExistingTests {
        files,
        reason: string_field(tests, "reason", place)?,
        next: string_field(tests, "next", place)?,
        base: optional_string(tests, "base", place)?,
        plain_restore: match tests.get("plainRestore") {
            None => None,
            Some(Value::Bool(plain)) => Some(*plain),
            Some(_) => return Err(format!("field `{place}plainRestore` must be a boolean")),
        },
    })
}

fn optional_string(
    object: &Map<String, Value>,
    name: &str,
    place: &str,
) -> Result<Option<String>, String> {
    match object.get(name) {
        None => Ok(None),
        Some(_) => string_field(object, name, place).map(Some),
    }
}

/// The reply to `{id, pattern, path}`: `{id, match}`. A malformed input gets
/// `{id, error}`, and the error names the missing field.
pub fn glob_reply(input: &Value) -> Value {
    let id = match id_of(input) {
        Ok(id) => id,
        Err(reply) => return reply,
    };
    let object = input.as_object().expect("id_of checked that");
    let read = || -> Result<(String, String), String> {
        Ok((
            string_field(object, "pattern", "")?,
            string_field(object, "path", "")?,
        ))
    };
    match read() {
        Ok((pattern, path)) => json!({"id": id, "match": glob::matches(&pattern, &path)}),
        Err(message) => error_reply(&id, message),
    }
}

/// The reply to `{id, context, request}`: `{id, decision}`, with `reason` and
/// `next` on a denial. A malformed input gets `{id, error}`, and the error
/// names the missing field.
pub fn tool_before_reply(input: &Value) -> Value {
    let id = match id_of(input) {
        Ok(id) => id,
        Err(reply) => return reply,
    };
    let object = input.as_object().expect("id_of checked that");
    type Read = (
        StepContext,
        TestConfigRepair,
        ExistingTests,
        Option<PendingRestore>,
        Vec<String>,
        String,
        Value,
    );
    let read = || -> Result<Read, String> {
        let context = object_field(object, "context")?;
        let repair = match context.get("testConfigRepair") {
            None | Some(Value::Bool(false)) => TestConfigRepair::Inactive,
            Some(Value::Bool(true)) => TestConfigRepair::Writable,
            Some(_) => return Err("field `context.testConfigRepair` must be a boolean".into()),
        };
        let restore = pending_restore(context)?;
        let tests = existing_tests(context)?;
        // The agent ids of the caller's own subagents that the open step's packet
        // dispatches now (contract 8, "Resuming the run's subagent").
        let own_agents = match context.get("ownAgents") {
            None => Vec::new(),
            Some(_) => list_field(context, "ownAgents", "context.")?,
        };
        let request = object_field(object, "request")?;
        let place = "context.";
        let step = StepContext {
            harness: string_field(context, "harness", place)?,
            step: string_field(context, "step", place)?,
            root: string_field(context, "root", place)?,
            may_write: list_field(context, "mayWrite", place)?,
            frozen: list_field(context, "frozen", place)?,
            harness_owned: list_field(context, "harnessOwned", place)?,
            scratchpad: match context.get("scratchpad") {
                None => None,
                Some(Value::String(folder)) => Some(folder.clone()),
                Some(_) => return Err("field `context.scratchpad` must be a string".into()),
            },
        };
        let tool = string_field(request, "tool", "request.")?;
        let args = request
            .get("args")
            .cloned()
            .ok_or_else(|| "missing field `request.args`".to_string())?;
        Ok((step, repair, tests, restore, own_agents, tool, args))
    };
    match read() {
        Ok((step, repair, tests, restore, own_agents, tool, args)) => {
            let folders: Vec<std::path::PathBuf> = input["evalFolders"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(Into::into)
                .collect();
            let mut reply =
                eval_boundary_at(std::path::Path::new(&step.root), &tool, &args, &folders)
                    .or_else(|| {
                        if input["context"]["eval"].as_bool() == Some(true) {
                            eval_question_denial(&tool, &args)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| {
                        // The same order as the session guard.
                        let decision = crate::restore::check(&step, restore.as_ref(), &tool, &args)
                            .or_else(|| {
                                own_agent_resume(&step, &tool, &args, |agent| {
                                    if own_agents.iter().any(|own| own == agent) {
                                        Ok(())
                                    } else {
                                        Err("The core does not know this agent as the session's own planner.".into())
                                    }
                                })
                            })
                            .unwrap_or_else(|| {
                                decide_guarded(&step, &[], &tool, &args, None, repair, false)
                            });
                        match decision {
                            Decision::Allow => {
                                crate::existing_tests::check(&step.root, &tests, &tool, &args)
                                    .unwrap_or(Decision::Allow)
                            }
                            denial => denial,
                        }
                    })
                    .to_json();
            reply["id"] = id;
            reply
        }
        Err(message) => error_reply(&id, message),
    }
}
