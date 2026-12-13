//! Session tool calls that the planning steps may make (contract section 8, #503).
//!
//! At `questions` and `plan-approval` the guard denies tools outside the known
//! map, because Code Mode code can reach the harness server with `fetch`. The
//! guard allows a literal read-only session call, a literal metadata call of this
//! session or a literal catalog lookup.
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
    /// A literal metadata action of this session: `work.name` with only a `title`, or
    /// `session.link` and `session.unlink` with only their link. It changes what OpenChamber
    /// shows for this session. It writes no file, renames no branch and starts no session.
    Metadata,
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
    } else if object
        .get("parameters")
        .and_then(Value::as_object)
        .is_some_and(|parameters| metadata_only(action, parameters))
    {
        SessionCall::Metadata
    } else {
        SessionCall::Other
    })
}

/// Session actions that change only what OpenChamber shows for this session.
pub const METADATA_ACTIONS: &[&str] = &["work.name", "session.link", "session.unlink"];

/// Whether `parameters` hold exactly the metadata form of `action`:
///
/// - `work.name`: only a `title` string. A `branch` renames a git branch.
/// - `session.link`: only a `link` object with `url`, `title`, `kind` (`change` or `issue`)
///   and an optional `identifier`, all strings.
/// - `session.unlink`: only a `url` or only an `identifier` string.
///
/// A `sessionId` names another session, so it keeps the general rule, as any other key does.
fn metadata_only(action: &str, parameters: &serde_json::Map<String, Value>) -> bool {
    let only = |object: &serde_json::Map<String, Value>, required: &[&str], optional: &[&str]| {
        required
            .iter()
            .all(|key| object.get(*key).is_some_and(Value::is_string))
            && object.iter().all(|(key, value)| {
                (required.contains(&key.as_str()) || optional.contains(&key.as_str()))
                    && value.is_string()
            })
    };
    match action {
        "work.name" => only(parameters, &["title"], &[]),
        "session.link" => {
            parameters.len() == 1
                && parameters
                    .get("link")
                    .and_then(Value::as_object)
                    .is_some_and(|link| {
                        only(link, &["url", "title", "kind"], &["identifier"])
                            && matches!(link["kind"].as_str(), Some("change" | "issue"))
                    })
        }
        "session.unlink" => {
            parameters.len() == 1
                && (only(parameters, &["url"], &[]) || only(parameters, &["identifier"], &[]))
        }
        _ => false,
    }
}

/// Drops `word` and the whitespace after it, when `text` starts with that word.
fn keyword<'a>(text: &'a str, word: &str) -> &'a str {
    match text.strip_prefix(word) {
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
        _ => text,
    }
}

/// The object in one literal call with optional `return`, `await` and `;`.
fn literal_argument(code: &str, prefixes: &[&str]) -> Option<Value> {
    let code = keyword(keyword(code.trim(), "return"), "await");
    let rest = prefixes
        .iter()
        .find_map(|prefix| code.strip_prefix(prefix))?;
    // Parse one literal and read where it ends; never search for `)`.
    let mut reader = Literal { text: rest, at: 0 };
    let value = reader.value(0)?;
    let after = rest[reader.at..].trim_start_matches(json_whitespace);
    let after = after.strip_prefix(')')?.trim();
    let after = after.strip_prefix(';').unwrap_or(after).trim();
    (value.is_object() && after.is_empty()).then_some(value)
}

/// A reader for one JavaScript object literal that holds only data: objects, arrays,
/// strings, numbers, `true`, `false` and `null`. Keys are strings or plain ASCII names.
/// Strings use `"` or `'` and the JSON escapes. A trailing comma is allowed. Anything else,
/// such as a name as a value, a template string, a comment or a spread, ends the reading.
/// A repeated key and `__proto__` end it too: JavaScript keeps the last value of a
/// repeated key, and `__proto__` sets the prototype instead of a key.
struct Literal<'a> {
    text: &'a str,
    at: usize,
}

impl Literal<'_> {
    const MAX_DEPTH: usize = 16;

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while self.peek().is_some_and(|b| json_whitespace(b as char)) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.space();
        let found = self.peek() == Some(byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > Self::MAX_DEPTH {
            return None;
        }
        self.space();
        match self.peek()? {
            b'{' => self.object(depth),
            b'[' => self.array(depth),
            b'"' | b'\'' => self.string().map(Value::String),
            b'-' | b'0'..=b'9' => self.number(),
            _ => match self.name()?.as_str() {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                "null" => Some(Value::Null),
                _ => None,
            },
        }
    }

    fn object(&mut self, depth: usize) -> Option<Value> {
        self.at += 1;
        let mut object = serde_json::Map::new();
        loop {
            if self.eat(b'}') {
                return Some(Value::Object(object));
            }
            self.space();
            let key = match self.peek()? {
                b'"' | b'\'' => self.string()?,
                _ => self.name()?,
            };
            if key == "__proto__" || object.contains_key(&key) || !self.eat(b':') {
                return None;
            }
            let value = self.value(depth + 1)?;
            object.insert(key, value);
            if !self.eat(b',') {
                return self.eat(b'}').then_some(Value::Object(object));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Value> {
        self.at += 1;
        let mut array = Vec::new();
        loop {
            if self.eat(b']') {
                return Some(Value::Array(array));
            }
            array.push(self.value(depth + 1)?);
            if !self.eat(b',') {
                return self.eat(b']').then_some(Value::Array(array));
            }
        }
    }

    /// A plain ASCII name: a letter, `_` or `$`, then letters, digits, `_` or `$`.
    fn name(&mut self) -> Option<String> {
        let start = self.at;
        let part = |b: u8, first: bool| {
            b.is_ascii_alphabetic() || b == b'_' || b == b'$' || (!first && b.is_ascii_digit())
        };
        while self.peek().is_some_and(|b| part(b, self.at == start)) {
            self.at += 1;
        }
        (self.at > start).then(|| self.text[start..self.at].to_string())
    }

    /// A JSON number; JavaScript forms such as `0x1f` or `.5` end the reading.
    fn number(&mut self) -> Option<Value> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            self.at += 1;
        }
        serde_json::from_str::<serde_json::Number>(&self.text[start..self.at])
            .ok()
            .map(Value::Number)
    }

    /// A string in `"` or `'` with the JSON escapes, and `\'`.
    fn string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        self.at += 1;
        let mut out = String::new();
        let mut units: Vec<u16> = Vec::new();
        loop {
            let byte = self.peek()?;
            if byte != b'\\' || self.text.as_bytes().get(self.at + 1) != Some(&b'u') {
                out.push_str(&String::from_utf16(&units).ok()?);
                units.clear();
            }
            match byte {
                b'\\' => {
                    let escape = *self.text.as_bytes().get(self.at + 1)?;
                    self.at += 2;
                    let decoded = match escape {
                        b'"' => '"',
                        b'\'' => '\'',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hex = self.text.get(self.at..self.at + 4)?;
                            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                                return None;
                            }
                            units.push(u16::from_str_radix(hex, 16).ok()?);
                            self.at += 4;
                            continue;
                        }
                        _ => return None,
                    };
                    out.push(decoded);
                }
                b if b == quote => {
                    self.at += 1;
                    return Some(out);
                }
                b if b < 0x20 => return None,
                _ => {
                    // Copy one whole UTF-8 character.
                    let c = self.text[self.at..].chars().next()?;
                    out.push(c);
                    self.at += c.len_utf8();
                }
            }
        }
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
            "work.name",
            "session.link",
            "session.unlink",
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
            // JavaScript object literals of plain data.
            r#"tools.openchamber({action: "session.list"})"#.into(),
            r#"tools.openchamber({'action': 'session.list'})"#.into(),
            r#"tools.openchamber({ action: "session.list", parameters: { limit: 5, all: true, x: null, ids: ["a", 'b',], }, })"#.into(),
            r#"tools.openchamber({action: 'session\u002elist', parameters: {$a: 1, _b: -1.5e3}})"#.into(),
        ] {
            rows.push((text, SessionCall::ReadOnly));
        }
        // A search of the openchamber catalog.
        for text in [
            r#"search({"namespace":"openchamber"})"#,
            r#"return search({"namespace":"openchamber"});"#,
            r#"return await search({"namespace":"openchamber"})"#,
            r#"search({namespace: 'openchamber'})"#,
        ] {
            rows.push((text.into(), SessionCall::Discovery));
        }
        // A metadata call of this session.
        for text in [
            r#"tools.openchamber({action: "work.name", parameters: {title: "Login fix"}})"#,
            r#"tools.openchamber({action: "session.link", parameters: {link: {url: "https://x/1", title: "x", kind: "change", identifier: "!1"}}})"#,
            r#"tools.openchamber({action: "session.link", parameters: {link: {url: "https://x/1", title: "x", kind: "issue"}}})"#,
            r#"tools.openchamber({action: "session.unlink", parameters: {url: "https://x/1"}})"#,
            r#"tools.openchamber({action: "session.unlink", parameters: {identifier: "!1"}})"#,
        ] {
            rows.push((text.into(), SessionCall::Metadata));
        }
        // Other forms of the metadata actions.
        for text in [
            r#"tools.openchamber({action: "work.name", parameters: {title: "x", branch: "x"}})"#,
            r#"tools.openchamber({action: "work.name", parameters: {title: "x", sessionId: "s"}})"#,
            r#"tools.openchamber({action: "work.name", parameters: {title: 1}})"#,
            r#"tools.openchamber({action: "session.link", parameters: {link: {url: "u", title: "t"}}})"#,
            r#"tools.openchamber({action: "session.link", parameters: {link: {url: "u", title: "t", kind: "pr"}}})"#,
            r#"tools.openchamber({action: "session.link", parameters: {link: {url: "u", title: "t", kind: "issue", x: "y"}}})"#,
            r#"tools.openchamber({action: "session.link", parameters: {sessionId: "s", link: {url: "u", title: "t", kind: "issue"}}})"#,
            r#"tools.openchamber({action: "session.unlink", parameters: {url: "u", identifier: "i"}})"#,
            r#"tools.openchamber({action: "session.unlink", parameters: {}})"#,
        ] {
            rows.push((text.into(), SessionCall::Other));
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
            "tools.openchamber({\"action\": `session.list`})",
            // JavaScript that is not plain data.
            r#"tools.openchamber({action: name})"#,
            r#"tools.openchamber({...a, action: "session.list"})"#,
            r#"tools.openchamber({__proto__: {}, action: "session.list"})"#,
            r#"tools.openchamber({"__proto__": {}, "action": "session.list"})"#,
            r#"tools.openchamber({action: "session.list" /* note */})"#,
            r#"tools.openchamber({action: "session.list", "action": "session.create"})"#,
            r#"tools.openchamber({action: 'session.list', 'action': "session.create"})"#,
            r#"tools.openchamber({action: "session.list", parameters: {n: 0x1f}})"#,
            r#"tools.openchamber({action: "session.list", parameters: {n: .5}})"#,
            r#"tools.openchamber({action: 'session\x2elist'})"#,
            r#"tools.openchamber({[k]: "session.list"})"#,
            r#"tools.openchamber({action: "session.list",,})"#,
            r#"tools.openchamber({1action: "session.list"})"#,
            "tools.openchamber({action: \"session\nlist\"})",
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
