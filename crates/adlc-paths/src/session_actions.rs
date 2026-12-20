//! A focused check of visible OpenChamber session actions (contract section 8).
//!
//! This reads direct calls and literal calls visible in Code Mode. It is not a
//! sandbox: JavaScript can reach tools or the harness in forms this reader does
//! not see.

use crate::decide::Decision;
use serde_json::{Map, Value};

/// Decide a visible OpenChamber action, or leave unrelated tools to the other rules.
pub(crate) fn check(
    harness: &str,
    caller: Option<&str>,
    is_run_session: &dyn Fn(&str) -> bool,
    root: &str,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    if !harness.eq_ignore_ascii_case("opencode") {
        return None;
    }
    if crate::tools::is_openchamber_tool(tool) {
        return Some(action(caller, is_run_session, root, args));
    }
    if !tool.eq_ignore_ascii_case("execute") {
        return None;
    }
    let code = args.get("code")?.as_str()?;
    let tokens = lex(code);
    let mut found = false;
    let mut i = 0;
    while i < tokens.len() {
        // A template with interpolation can contain executable calls. The lexer
        // cannot prove which part of such a template is code.
        if matches!(&tokens[i], Token::UnclearTemplate) {
            return Some(unreadable());
        }
        if !matches!(&tokens[i], Token::Ident(name) if name == "tools") {
            i += 1;
            continue;
        }
        let after = match tokens.get(i + 1..) {
            Some([Token::Punct('.'), Token::Ident(name), ..])
                if crate::tools::is_openchamber_tool(name) =>
            {
                i + 3
            }
            Some([Token::Punct('?'), Token::Punct('.'), Token::Ident(name), ..])
                if crate::tools::is_openchamber_tool(name) =>
            {
                i + 4
            }
            Some(
                [
                    Token::Punct('?'),
                    Token::Punct('.'),
                    Token::Punct('['),
                    Token::String(name),
                    Token::Punct(']'),
                    ..,
                ],
            ) if crate::tools::is_openchamber_tool(name) => i + 6,
            Some(
                [
                    Token::Punct('['),
                    Token::String(name),
                    Token::Punct(']'),
                    ..,
                ],
            ) if crate::tools::is_openchamber_tool(name) => i + 4,
            // A computed member visibly naming OpenChamber is not a literal call.
            Some([Token::Punct('['), rest @ ..]) => {
                let end = rest.iter().position(|token| *token == Token::Punct(']'));
                if rest[..end.unwrap_or(rest.len())].iter().any(|token| {
                    matches!(token, Token::String(s) | Token::Ident(s) if s.contains("openchamber"))
                }) {
                    return Some(unreadable());
                }
                i += 1;
                continue;
            }
            _ => {
                i += 1;
                continue;
            }
        };
        found = true;
        if tokens.get(after) != Some(&Token::Punct('(')) {
            return Some(unreadable());
        }
        let mut parser = Parser {
            tokens: &tokens,
            pos: after + 1,
        };
        let Some(value) = parser.value(0) else {
            return Some(unreadable());
        };
        if tokens.get(parser.pos) != Some(&Token::Punct(')')) {
            return Some(unreadable());
        }
        if let denial @ Decision::Deny { .. } = action(caller, is_run_session, root, &value) {
            return Some(denial);
        }
        i = parser.pos + 1;
    }
    found.then_some(Decision::Allow)
}

fn unreadable() -> Decision {
    deny(
        "Cannot safely read this visible OpenChamber call.",
        "Use a direct OpenChamber call with literal action and parameters, or use literal objects in each visible Code Mode call.",
    )
}

fn deny(reason: &str, next: &str) -> Decision {
    Decision::Deny {
        reason: reason.into(),
        next: next.into(),
    }
}

/// OpenChamber actions that read state or wake the calling session, without a
/// command or a project write. Other argument shapes keep their normal checks.
pub(crate) fn read_action(args: &Value) -> bool {
    let Some(object) = args.as_object() else {
        return false;
    };
    if object
        .keys()
        .any(|key| key != "action" && key != "parameters")
    {
        return false;
    }
    let Some(name) = object.get("action").and_then(Value::as_str) else {
        return false;
    };
    let empty = Map::new();
    let parameters = match object.get("parameters") {
        None => &empty,
        Some(Value::Object(parameters)) => parameters,
        Some(_) => return false,
    };
    if crate::tools::is_harness_read_tool("opencode", "openchamber", args) {
        return true;
    }
    if name == "wait.start" && parameters.contains_key("directory") {
        let mut scoped = parameters.clone();
        if !scoped.remove("directory").is_some_and(|v| v.is_string()) {
            return false;
        }
        return crate::tools::wait_source(&Value::Object(scoped));
    }
    if matches!(
        name,
        "session.list"
            | "session.status"
            | "session.messages"
            | "projects.list"
            | "models.list"
            | "models.search"
            | "machines.list"
            | "watch.list"
            | "watch.read"
            | "folder.list"
            | "pool.list"
            | "pool.status"
            | "pool.result"
    ) {
        return true;
    }
    if name == "lead.decisions" {
        return parameters
            .keys()
            .all(|key| matches!(key.as_str(), "directory" | "projectId" | "before"));
    }
    if matches!(name, "lead.brief" | "lead.digest") {
        return parameters
            .keys()
            .all(|key| matches!(key.as_str(), "directory" | "projectId"));
    }
    name == "pool.knowledge"
        && parameters.iter().all(|(key, value)| match key.as_str() {
            "directory" | "projectId" | "poolId" => value.is_string(),
            "pool" => value.as_object().is_some_and(|pool| {
                pool.keys()
                    .all(|key| matches!(key.as_str(), "query" | "after" | "limit"))
            }),
            _ => false,
        })
}

fn action(
    caller: Option<&str>,
    is_run_session: &dyn Fn(&str) -> bool,
    root: &str,
    args: &Value,
) -> Decision {
    let Some(object) = args.as_object() else {
        return unreadable();
    };
    if object
        .keys()
        .any(|key| key != "action" && key != "parameters")
    {
        return unreadable();
    }
    let Some(name) = object.get("action").and_then(Value::as_str) else {
        return unreadable();
    };
    let empty = Map::new();
    let parameters = match object.get("parameters") {
        None => &empty,
        Some(Value::Object(parameters)) => parameters,
        Some(_) => return unreadable(),
    };
    if name == "wait.start"
        && parameters.contains_key("directory")
        && !local_scope(parameters, root)
    {
        return scope_denial();
    }
    if read_action(args) || name == "file.open" {
        return Decision::Allow;
    }
    if matches!(name, "wait.list" | "wait.start" | "wait.stop") {
        return deny(
            "This OpenChamber wait is not a supported read-only wait.",
            "Use wait.list, wait.stop, or wait.start with a timer or pull request source.",
        );
    }
    if !local_scope(parameters, root) {
        return scope_denial();
    }
    if name == "session.create" {
        let allowed = [
            "directory",
            "title",
            "prompt",
            "model",
            "agent",
            "variant",
            "returnResult",
            "ownWork",
            "directionId",
        ];
        return if parameters.get("ownWork") == Some(&Value::Bool(true))
            && parameters.keys().all(|key| allowed.contains(&key.as_str()))
        {
            Decision::Allow
        } else {
            deny(
                "OpenChamber can create only a child session for this run in the same project.",
                "Use session.create with ownWork true and no project, target, worktree or other unverified selector.",
            )
        };
    }
    let (allowed, default_caller): (&[&str], bool) = match name {
        "session.send" => (
            &[
                "directory",
                "sessionId",
                "prompt",
                "model",
                "agent",
                "variant",
                "returnResult",
                "directionId",
            ],
            false,
        ),
        "session.fork" => (
            &[
                "directory",
                "sessionId",
                "messageId",
                "prompt",
                "model",
                "agent",
                "variant",
                "returnResult",
                "directionId",
            ],
            false,
        ),
        "session.archive" => (&["directory", "sessionId"], false),
        "session.markDone" | "session.track" => (&["directory", "sessionId"], true),
        "work.name" => (&["directory", "sessionId", "title", "branch"], true),
        "session.link" => (&["directory", "sessionId", "link"], true),
        "session.unlink" => (&["directory", "sessionId", "url", "identifier"], true),
        _ => {
            return deny(
                "This OpenChamber action is not a known read, wait or session-targeted write.",
                "Use a known read or wait action, or a session action that targets this run.",
            );
        }
    };
    if !parameters.keys().all(|key| allowed.contains(&key.as_str())) {
        return deny(
            "This OpenChamber write has an unknown selector or parameter.",
            "Use only the documented parameters for a session in this run.",
        );
    }
    let target = match parameters.get("sessionId") {
        Some(Value::String(id)) if !id.is_empty() => Some(id.as_str()),
        None if default_caller => caller.filter(|id| !id.is_empty()),
        _ => None,
    };
    if target.is_some_and(|id| caller == Some(id) || is_run_session(id)) {
        Decision::Allow
    } else {
        deny(
            "OpenChamber writes may target only the calling session or a known session of this run.",
            "Name the calling session or a session recorded in this run's tree.",
        )
    }
}

fn local_scope(parameters: &Map<String, Value>, root: &str) -> bool {
    if parameters.contains_key("projectId") || parameters.contains_key("target") {
        return false;
    }
    match parameters.get("directory") {
        None => true,
        Some(Value::String(directory)) if !root.is_empty() && !directory.is_empty() => {
            // Do not resolve aliases or symlinks: the guard cannot prove their
            // OpenChamber project. Only the exact root spelling is accepted.
            directory == root
        }
        _ => false,
    }
}

fn scope_denial() -> Decision {
    deny(
        "The OpenChamber write has a project, directory or machine selector that the guard cannot verify.",
        "Omit projectId and target, and omit directory or use the run's exact root directory.",
    )
}

#[derive(Debug, PartialEq)]
enum Token {
    Ident(String),
    String(String),
    Number(String),
    Punct(char),
    Other,
    UnclearTemplate,
}

// Tokenize only enough JavaScript to find literal tool calls. Strings and
// comments are opaque, so prose in them is not mistaken for a call.
fn lex(code: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < code.len() {
        let rest = &code[pos..];
        let ch = rest.chars().next().expect("nonempty");
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else if rest.starts_with("//") {
            pos += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            pos += rest.find("*/").map_or(rest.len(), |end| end + 2);
        } else if ch == '/' && regex_can_start(&tokens) {
            let Some(end) = regex_end(rest) else {
                // A malformed or unreadable regex can conceal a later call.
                tokens.push(Token::UnclearTemplate);
                break;
            };
            pos += end;
            tokens.push(Token::Other);
        } else if ch == '\'' || ch == '"' {
            let (end, value) = string_literal(rest, ch);
            pos += end;
            tokens.push(value.map_or(Token::Other, Token::String));
        } else if ch == '`' {
            let mut end = 1;
            let mut escaped = false;
            for c in rest[1..].chars() {
                end += c.len_utf8();
                if !escaped && c == '`' {
                    break;
                }
                escaped = !escaped && c == '\\';
            }
            let text = &rest[..end];
            tokens.push(if template_mentions_tool(text) {
                Token::UnclearTemplate
            } else {
                Token::Other
            });
            pos += end;
        } else if ch.is_ascii_alphabetic() || ch == '_' || ch == '$' {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(rest.len());
            tokens.push(Token::Ident(rest[..end].into()));
            pos += end;
        } else if ch.is_ascii_digit()
            || (ch == '-' && rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
        {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
                .unwrap_or(rest.len());
            tokens.push(Token::Number(rest[..end].into()));
            pos += end;
        } else {
            tokens.push(Token::Punct(ch));
            pos += ch.len_utf8();
        }
    }
    tokens
}

// Literal template text is not code. Only interpolation expressions can call a tool.
fn template_mentions_tool(text: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = text[start..].find("${") {
        let expression = start + offset + 2;
        let mut depth = 1usize;
        let mut quote = None;
        let mut escaped = false;
        let mut end = None;
        for (index, ch) in text[expression..].char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if quote.is_some() && ch == '\\' {
                escaped = true;
                continue;
            }
            if let Some(delimiter) = quote {
                if ch == delimiter {
                    quote = None;
                }
                continue;
            }
            match ch {
                '\'' | '"' => quote = Some(ch),
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(expression + index);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end.unwrap_or(text.len());
        if text[expression..end].contains("openchamber") {
            return true;
        }
        if end == text.len() {
            break;
        }
        start = end + 1;
    }
    false
}

// A slash at the start of an expression can open a regular expression. Consume it
// as one token, including character classes, before looking for comments or calls.
fn regex_can_start(tokens: &[Token]) -> bool {
    if tokens.last() == Some(&Token::Punct(')')) {
        let mut depth = 0;
        for (index, token) in tokens.iter().enumerate().rev() {
            match token {
                Token::Punct(')') => depth += 1,
                Token::Punct('(') => {
                    depth -= 1;
                    if depth == 0 {
                        return index.checked_sub(1).and_then(|i| tokens.get(i)).is_some_and(|t| {
                            matches!(t, Token::Ident(word) if matches!(word.as_str(), "if" | "while" | "for" | "with" | "switch" | "catch"))
                        });
                    }
                }
                _ => {}
            }
        }
    }
    match tokens.last() {
        None => true,
        Some(Token::Punct(ch)) => "=([{,:;!?&|+-*%~<>".contains(*ch),
        Some(Token::Ident(word)) => matches!(
            word.as_str(),
            "return" | "throw" | "case" | "yield" | "await"
        ),
        _ => false,
    }
}

fn regex_end(text: &str) -> Option<usize> {
    let mut in_class = false;
    let mut escaped = false;
    for (offset, ch) in text[1..].char_indices() {
        let end = 1 + offset + ch.len_utf8();
        if escaped {
            escaped = false;
        } else {
            match ch {
                '\\' => escaped = true,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => {
                    let flags = text[end..]
                        .bytes()
                        .take_while(u8::is_ascii_alphabetic)
                        .count();
                    return Some(end + flags);
                }
                '\n' | '\r' => return None,
                _ => {}
            }
        }
    }
    None
}

// Convert a simple JS quoted string to JSON before decoding escapes. Unsupported
// JS-only escapes fail closed rather than changing a key or selector's meaning.
fn string_literal(text: &str, quote: char) -> (usize, Option<String>) {
    let mut json = String::from("\"");
    let mut escaped = false;
    for (offset, ch) in text[1..].char_indices() {
        let end = 1 + offset + ch.len_utf8();
        if escaped {
            match ch {
                '\'' if quote == '\'' => json.push('\''),
                '"' if quote == '\'' => json.push_str("\\\""),
                '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u' => {
                    json.push('\\');
                    json.push(ch);
                }
                _ => return (end, None),
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            json.push('"');
            return (end, serde_json::from_str(&json).ok());
        } else if ch == '"' {
            json.push_str("\\\"");
        } else {
            json.push(ch);
        }
    }
    (text.len(), None)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl Parser<'_> {
    fn take(&mut self, ch: char) -> bool {
        if self.tokens.get(self.pos) == Some(&Token::Punct(ch)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth >= 64 {
            return None;
        }
        match self.tokens.get(self.pos)? {
            Token::String(text) => {
                self.pos += 1;
                Some(Value::String(text.clone()))
            }
            Token::Number(text) => {
                self.pos += 1;
                serde_json::from_str(text).ok()
            }
            Token::Ident(text) if matches!(text.as_str(), "true" | "false" | "null") => {
                self.pos += 1;
                serde_json::from_str(text).ok()
            }
            Token::Punct('{') => {
                self.pos += 1;
                let mut object = Map::new();
                while !self.take('}') {
                    let key = match self.tokens.get(self.pos)? {
                        Token::String(key) | Token::Ident(key) => key.clone(),
                        _ => return None,
                    };
                    self.pos += 1;
                    if !self.take(':') || object.contains_key(&key) {
                        return None;
                    }
                    object.insert(key, self.value(depth + 1)?);
                    if !self.take(',') {
                        if !self.take('}') {
                            return None;
                        }
                        break;
                    }
                }
                Some(Value::Object(object))
            }
            Token::Punct('[') => {
                self.pos += 1;
                let mut array = Vec::new();
                while !self.take(']') {
                    array.push(self.value(depth + 1)?);
                    if !self.take(',') {
                        if !self.take(']') {
                            return None;
                        }
                        break;
                    }
                }
                Some(Value::Array(array))
            }
            _ => None,
        }
    }
}
