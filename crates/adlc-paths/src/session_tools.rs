//! Session tool calls that the planning steps may make (contract section 8, #503).
//!
//! At `questions` and `plan-approval` the guard denies tools outside the known
//! map, because Code Mode code can reach the harness server with `fetch`. The
//! guard allows a literal read-only session call, a literal task name or a literal
//! catalog lookup.
//! This module recognizes those shapes and nothing else.

use serde_json::Value;

/// Session actions that only read. `file.open` shows a file to the person, such as the
/// spec that the plan approval links (contract section 7.2, "Packet field: `openSpec`").
pub const READ_ONLY_ACTIONS: &[&str] = &[
    "session.list",
    "session.status",
    "session.messages",
    "projects.list",
    "file.open",
];

/// A recognized session call or catalog lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionCall {
    /// A read-only action, such as `session.list`.
    ReadOnly,
    /// A lookup of the OpenChamber tool in the Code Mode catalog.
    Discovery,
    /// `work.name` with only a `title`: it renames the task that OpenChamber shows for this
    /// worktree. It writes no file, renames no branch and starts no session.
    TaskName,
    /// Any other action: it may start, message or change other sessions.
    Other,
}

/// Recognizes a direct `openchamber` call, or Code Mode `execute` with one
/// literal session call or OpenChamber catalog search. Anything else is `None`.
pub fn session_call(tool: &str, args: &Value) -> Option<SessionCall> {
    if tool.eq_ignore_ascii_case("openchamber") {
        return inner_call(args);
    }
    if !tool.eq_ignore_ascii_case("execute") {
        return None;
    }
    let object = args.as_object()?;
    if object.len() != 1 {
        return None;
    }
    let code = object.get("code")?.as_str()?;
    if let Some(value) = literal_argument(code, &["search("]) {
        let object = value.as_object()?;
        return (object.len() == 1 && object.get("namespace")?.as_str()? == "openchamber")
            .then_some(SessionCall::Discovery);
    }
    inner_call(&literal_argument(
        code,
        &["tools.openchamber(", "tools[\"openchamber\"]("],
    )?)
}

/// The arguments of the session tool: `action` and, optionally, `parameters`.
fn inner_call(args: &Value) -> Option<SessionCall> {
    let object = args.as_object()?;
    if object
        .keys()
        .any(|key| key != "action" && key != "parameters")
    {
        return None;
    }
    let action = object.get("action")?.as_str()?;
    if object.get("parameters").is_some_and(|p| !p.is_object()) {
        return None;
    }
    Some(if READ_ONLY_ACTIONS.contains(&action) {
        SessionCall::ReadOnly
    } else if action == TASK_NAME_ACTION && task_name_only(object.get("parameters")) {
        SessionCall::TaskName
    } else {
        SessionCall::Other
    })
}

/// The session action that names the worktree's task.
pub const TASK_NAME_ACTION: &str = "work.name";

/// Whether `parameters` hold only a `title` string. A `branch` renames a git branch, and a
/// `sessionId` names another session's worktree, so either keeps the general rule.
fn task_name_only(parameters: Option<&Value>) -> bool {
    parameters.and_then(Value::as_object).is_some_and(|object| {
        object.len() == 1 && object.get("title").is_some_and(Value::is_string)
    })
}

/// Drops `word` and the whitespace after it, when `text` starts with that word.
fn keyword<'a>(text: &'a str, word: &str) -> &'a str {
    match text.strip_prefix(word) {
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
        _ => text,
    }
}

/// The JSON object in one literal call with optional `return`, `await` and `;`.
fn literal_argument(code: &str, prefixes: &[&str]) -> Option<Value> {
    let code = keyword(keyword(code.trim(), "return"), "await");
    let rest = prefixes
        .iter()
        .find_map(|prefix| code.strip_prefix(prefix))?;
    // Parse one JSON value and read where it ends; never search for `)`.
    let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
    let value = values.next()?.ok()?;
    let after = rest[values.byte_offset()..].trim_start_matches(json_whitespace);
    let after = after.strip_prefix(')')?.trim();
    let after = after.strip_prefix(';').unwrap_or(after).trim();
    let unique = serde_json::from_str::<UniqueKeys>(&rest[..values.byte_offset()]).is_ok();
    (value.is_object() && after.is_empty() && unique).then_some(value)
}

/// Any JSON value whose objects never repeat a key, at any depth. Parsing
/// keeps one value per key, so a repeated key could hide an action.
struct UniqueKeys;

impl<'de> serde::Deserialize<'de> for UniqueKeys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueKeysVisitor)
    }
}

struct UniqueKeysVisitor;

impl<'de> serde::de::Visitor<'de> for UniqueKeysVisitor {
    type Value = UniqueKeys;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON without repeated object keys")
    }

    fn visit_bool<E>(self, _: bool) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_i64<E>(self, _: i64) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_u64<E>(self, _: u64) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_f64<E>(self, _: f64) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_str<E>(self, _: &str) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_unit<E>(self) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<UniqueKeys, A::Error> {
        while seq.next_element::<UniqueKeys>()?.is_some() {}
        Ok(UniqueKeys)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<UniqueKeys, A::Error> {
        let mut keys = std::collections::BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(serde::de::Error::custom("a key is repeated"));
            }
            map.next_value::<UniqueKeys>()?;
        }
        Ok(UniqueKeys)
    }
}

fn json_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn code(text: &str) -> Option<SessionCall> {
        session_call("execute", &json!({ "code": text }))
    }

    const LIST: &str = r#"tools.openchamber({"action": "session.list", "parameters": {}})"#;

    #[test]
    fn reads_every_read_only_action_and_marks_others() {
        for action in READ_ONLY_ACTIONS {
            let args = json!({"action": action, "parameters": {"query": "x"}});
            assert_eq!(
                session_call("OpenChamber", &args),
                Some(SessionCall::ReadOnly)
            );
        }
        for action in [
            "session.create",
            "session.send",
            "pr.watch",
            "made.up",
            TASK_NAME_ACTION,
        ] {
            assert_eq!(
                session_call("openchamber", &json!({ "action": action })),
                Some(SessionCall::Other)
            );
            let text = format!(r#"return await tools.openchamber({{"action": "{action}"}})"#);
            assert_eq!(code(&text), Some(SessionCall::Other), "{text}");
        }
    }

    #[test]
    fn accepts_one_literal_call_or_catalog_search() {
        let mut rows: Vec<(String, SessionCall)> = Vec::new();
        // One literal call, with an optional return, await and semicolon.
        for text in [
            LIST.to_string(),
            format!("return {LIST}"),
            format!("await {LIST}"),
            format!("return await {LIST}"),
            format!("  \n return   await\t{LIST} ;  \n"),
            format!("{LIST};"),
            r#"tools.openchamber( {"action":"session.status"} )"#.into(),
            r#"tools["openchamber"]({"action":"projects.list"})"#.into(),
            r#"tools.openchamber({"action":"session.list","parameters":{"a":{"id":1},"b":{"id":2}}})"#.into(),
        ] {
            rows.push((text, SessionCall::ReadOnly));
        }
        // A search of the openchamber catalog.
        for text in [
            r#"search({"namespace":"openchamber"})"#,
            r#"return search({"namespace":"openchamber"});"#,
            r#"return await search({"namespace":"openchamber"})"#,
        ] {
            rows.push((text.into(), SessionCall::Discovery));
        }
        for (text, want) in rows {
            assert_eq!(code(&text), Some(want), "{text}");
        }
    }

    #[test]
    fn rejects_every_other_code_shape() {
        for text in [
            "",
            "tools.openchamber()",
            &format!("{LIST} // note"),
            &format!("{LIST} /* note */"),
            &format!("{LIST}; {LIST}"),
            &format!("{LIST};;"),
            r#"tools.openchamber({"action":"session.list"}, 1)"#,
            r#"tools.openchamber(tools.openchamber({"action":"session.list"}))"#,
            r#"tools.openchamber({action: "session.list"})"#,
            r#"tools.openchamber({'action': 'session.list'})"#,
            "tools.openchamber({\"action\": `session.list`})",
            "const a = {\"action\": \"session.list\"}; return tools.openchamber(a)",
            "tools.openchamber(a)",
            r#"tools.openchamber ({"action":"session.list"})"#,
            r#"tools.openchamber_render({"action":"session.list"})"#,
            r#"tools.other.openchamber({"action":"session.list"})"#,
            r#"tools['openchamber']({"action":"session.list"})"#,
            r#"returnawait tools.openchamber({"action":"session.list"})"#,
            r#"await return tools.openchamber({"action":"session.list"})"#,
            r#"tools.openchamber(["session.list"])"#,
            r#"tools.openchamber({"action":"session.list"}).then(fetch)"#,
            r#"fetch("/api"); tools.openchamber({"action":"session.list"})"#,
            r#"tools.openchamber({"action":"session.list"}"#,
            // Repeated keys at any depth.
            r#"tools.openchamber({"action":"session.list","action":"session.create"})"#,
            r#"tools.openchamber({"action":"session.list","\u0061ction":"session.create"})"#,
            r#"tools.openchamber({"action":"session.list","parameters":{},"parameters":{}})"#,
            r#"tools.openchamber({"action":"session.list","parameters":{"id":"a","id":"b"}})"#,
            r#"tools.openchamber({"action":"session.list","parameters":{"x":[{"k":1,"k":2}]}})"#,
            // Searches other than one of the openchamber catalog.
            r#"search({})"#,
            r#"search({"namespace":"other"})"#,
            r#"search({"namespace":"openchamber","query":"session"})"#,
            r#"search({"namespace":"openchamber","namespace":"other"})"#,
            r#"search({namespace:"openchamber"})"#,
            r#"search({"namespace":"openchamber"}, 1)"#,
            r#"search({"namespace":"openchamber"}); fetch("/x")"#,
            r#"search({"namespace":"openchamber"}); tools.openchamber({"action":"session.list"})"#,
            r#"search({"namespace":"openchamber"}).items"#,
            r#"search({"namespace":"openchamber"}) // note"#,
            r#"search({"namespace":name})"#,
        ] {
            assert_eq!(code(text), None, "{text}");
        }
    }

    #[test]
    fn rejects_other_arguments_and_tools() {
        for args in [
            json!({"action": "session.list", "extra": 1}),
            json!({"action": 1}),
            json!({"parameters": {}}),
            json!({"action": "session.list", "parameters": "x"}),
            json!(["session.list"]),
        ] {
            assert_eq!(session_call("openchamber", &args), None, "{args}");
        }
        assert_eq!(
            session_call("execute", &json!({"code": LIST, "other": 1})),
            None
        );
        assert_eq!(session_call("execute", &json!({"code": 1})), None);
        assert_eq!(
            session_call("openchamber_render", &json!({"action": "session.list"})),
            None
        );
        assert_eq!(session_call("bash", &json!({"code": LIST})), None);
    }
}
