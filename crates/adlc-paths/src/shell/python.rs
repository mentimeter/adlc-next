//! Inline Python code that the guard can read: `python3 -I [-B] -c CODE [ARG…]` (contract
//! section 8, "Inline Python reads").
//!
//! The proof reads `CODE` with a small tokenizer and accepts only code that can reach no
//! program, no module and no file except through `open` calls it can see:
//!
//! - ASCII text only, so no identifier can normalise to another one;
//! - no name with `__`, and none of the names that run text as code or reach a namespace,
//!   such as `eval`, `exec`, `getattr` or `globals`;
//! - imports only of the modules in [`MODULES`], and only names from [`ATTRIBUTES`];
//! - every `.name` attribute in code, also inside f-string fields, from [`ATTRIBUTES`];
//! - every `open` is a call with at most a path, a literal mode and literal text options.
//!
//! An `open` with a write mode must name its file as one plain string literal. The proof
//! returns those files, so the guard judges them with the normal path rules.

/// The modules that the code may import. None of their attributes in [`ATTRIBUTES`] leads
/// to another module, a program or a file.
const MODULES: &[&str] = &["collections", "itertools", "json", "math", "re", "sys"];

/// The attribute names that code may use. None of them, on any object the code can reach,
/// leads to a module, a namespace, a frame or a file that `open` did not return.
const ATTRIBUTES: &[&str] = &[
    // json
    "JSONDecodeError",
    "dump",
    "dumps",
    "load",
    "loads",
    // sys
    "argv",
    "exit",
    "stderr",
    "stdin",
    "stdout",
    // re and its match objects
    "DOTALL",
    "I",
    "IGNORECASE",
    "M",
    "MULTILINE",
    "S",
    "VERBOSE",
    "X",
    "compile",
    "end",
    "escape",
    "findall",
    "finditer",
    "fullmatch",
    "group",
    "groupdict",
    "groups",
    "match",
    "search",
    "span",
    "start",
    "sub",
    "subn",
    // math
    "ceil",
    "floor",
    "fsum",
    "inf",
    "isclose",
    "isinf",
    "isnan",
    "log",
    "log10",
    "log2",
    "nan",
    "pi",
    "prod",
    "sqrt",
    // collections and itertools
    "Counter",
    "OrderedDict",
    "accumulate",
    "chain",
    "combinations",
    "defaultdict",
    "deque",
    "elements",
    "from_iterable",
    "groupby",
    "islice",
    "most_common",
    "namedtuple",
    "permutations",
    "product",
    "total",
    "zip_longest",
    // text
    "capitalize",
    "casefold",
    "center",
    "count",
    "decode",
    "encode",
    "endswith",
    "expandtabs",
    "find",
    "format",
    "index",
    "isalnum",
    "isalpha",
    "isdecimal",
    "isdigit",
    "isidentifier",
    "islower",
    "isnumeric",
    "isspace",
    "isupper",
    "join",
    "ljust",
    "lower",
    "lstrip",
    "partition",
    "removeprefix",
    "removesuffix",
    "replace",
    "rfind",
    "rindex",
    "rjust",
    "rpartition",
    "rsplit",
    "rstrip",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "swapcase",
    "title",
    "upper",
    "zfill",
    // lists, dicts and sets
    "add",
    "append",
    "clear",
    "copy",
    "difference",
    "discard",
    "extend",
    "fromkeys",
    "get",
    "insert",
    "intersection",
    "isdisjoint",
    "issubset",
    "issuperset",
    "items",
    "keys",
    "pop",
    "remove",
    "reverse",
    "setdefault",
    "sort",
    "symmetric_difference",
    "union",
    "update",
    "values",
    // files that `open` returned, and the standard streams
    "buffer",
    "close",
    "closed",
    "flush",
    "name",
    "read",
    "readline",
    "readlines",
    "write",
    "writelines",
    // numbers and exceptions
    "args",
    "bit_length",
    "imag",
    "real",
];

/// Names that run text as code, reach a namespace or a module by name, or start a prompt
/// that can run code.
const DENIED: &[&str] = &[
    "breakpoint",
    "compile",
    "delattr",
    "eval",
    "exec",
    "getattr",
    "globals",
    "help",
    "locals",
    "setattr",
    "vars",
];

/// Keyword options of `open` that only choose how text is read or written.
const OPEN_TEXT_OPTIONS: &[&str] = &["encoding", "errors", "newline"];

/// The files that `python3 -I [-B] -c CODE [ARG…]` writes, when the proof can read
/// `CODE`. `None` when it cannot, or when the words are another form. `-I` keeps the
/// working folder and the `PYTHON*` variables out of the import path.
pub(crate) fn inline_python(args: &[&str]) -> Option<Vec<String>> {
    let mut isolated = false;
    let mut at = 0;
    loop {
        match *args.get(at)? {
            "-I" => isolated = true,
            "-B" => {}
            "-c" => break,
            _ => return None,
        }
        at += 1;
    }
    if !isolated {
        return None;
    }
    code_writes(args.get(at + 1)?)
}

/// Whether `python3 -I [-B] -c CODE [ARG…]` only reads: the proof reads `CODE`, and it
/// opens no file for writing.
pub(crate) fn inline_python_reads(args: &[&str]) -> bool {
    inline_python(args).is_some_and(|writes| writes.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Name(String),
    /// A string literal. `plain` is the text of a literal without a prefix other than `r`
    /// and without `\`, `{` or `}`, which names the same text in every Python version.
    Text {
        plain: Option<String>,
    },
    Number,
    /// An operator or a delimiter, such as `.`, `(`, `,`, `=` or `**`.
    Op(String),
    /// The end of a logical line: a newline or `;` outside brackets.
    End,
}

/// The files `code` opens for writing, or `None` when the proof cannot read it.
fn code_writes(code: &str) -> Option<Vec<String>> {
    if !code.is_ascii() || code.contains(['\0', '\r']) {
        return None;
    }
    let chars: Vec<char> = code.chars().collect();
    let mut lexer = Lexer {
        chars: &chars,
        at: 0,
        tokens: Vec::new(),
    };
    lexer.code(false)?;
    check(&lexer.tokens)
}

struct Lexer<'a> {
    chars: &'a [char],
    at: usize,
    tokens: Vec<Token>,
}

impl Lexer<'_> {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    /// Code up to the end, or up to the `}` that closes an f-string field when `field` is
    /// set. In a field, a `:` outside brackets, or a `!` that is not `!=`, starts the
    /// conversion and the format spec, which run to the `}`. Returns `Some` when the code
    /// ends where it should.
    fn code(&mut self, field: bool) -> Option<()> {
        let mut depth = 0usize;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\x0c' => self.at += 1,
                '\n' => {
                    self.at += 1;
                    if depth == 0 {
                        if field {
                            return None;
                        }
                        self.tokens.push(Token::End);
                    }
                }
                '\\' => {
                    // Only a line continuation stands outside a string.
                    if self.peek(1) != Some('\n') {
                        return None;
                    }
                    self.at += 2;
                }
                '#' => {
                    // A comment in a field can hide its end; elsewhere it runs to the line end.
                    if field {
                        return None;
                    }
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        self.at += 1;
                    }
                }
                '\'' | '"' => self.string("")?,
                c if c.is_ascii_alphabetic() || c == '_' => {
                    let start = self.at;
                    while self
                        .peek(0)
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        self.at += 1;
                    }
                    let word: String = self.chars[start..self.at].iter().collect();
                    if matches!(self.peek(0), Some('\'' | '"')) {
                        self.string(&word)?;
                    } else {
                        self.tokens.push(Token::Name(word));
                    }
                }
                c if c.is_ascii_digit()
                    || (c == '.' && self.peek(1).is_some_and(|n| n.is_ascii_digit())) =>
                {
                    self.number()?;
                }
                '(' | '[' | '{' => {
                    depth += 1;
                    self.at += 1;
                    self.tokens.push(Token::Op(c.to_string()));
                }
                ')' | ']' => {
                    depth = depth.checked_sub(1)?;
                    self.at += 1;
                    self.tokens.push(Token::Op(c.to_string()));
                }
                '}' => {
                    if depth == 0 {
                        // The end of an f-string field.
                        if !field {
                            return None;
                        }
                        self.at += 1;
                        return Some(());
                    }
                    depth -= 1;
                    self.at += 1;
                    self.tokens.push(Token::Op("}".into()));
                }
                ':' | '!' if field && depth == 0 && (c == ':' || self.peek(1) != Some('=')) => {
                    self.at += 1;
                    return self.format_spec();
                }
                ';' if depth == 0 => {
                    self.at += 1;
                    self.tokens.push(Token::End);
                }
                _ => {
                    let start = self.at;
                    self.at += 1;
                    if !"+-*/%@&|^~<>=.,:;!".contains(c) {
                        return None;
                    }
                    // Operators of up to three characters, such as `==`, `**=` or `->`.
                    // `.`, `,` and `;` stand alone.
                    while !".,;".contains(c)
                        && self.at - start < 3
                        && self
                            .peek(0)
                            .is_some_and(|n| matches!(n, '=' | '*' | '/' | '<' | '>'))
                    {
                        self.at += 1;
                    }
                    self.tokens
                        .push(Token::Op(self.chars[start..self.at].iter().collect()));
                }
            }
        }
        if depth == 0 && !field {
            self.tokens.push(Token::End);
            Some(())
        } else {
            None
        }
    }

    /// A number: digits with `_`, an optional fraction and exponent and a `j`, or a
    /// hexadecimal, octal or binary integer. A name or a second `.` right after it is
    /// refused or read as its own token, so `1..real` is a number, `.` and `real`.
    fn number(&mut self) -> Option<()> {
        let digits = |lexer: &mut Self, radix: u32| {
            let start = lexer.at;
            while lexer.peek(0).is_some_and(|c| c.is_digit(radix) || c == '_') {
                lexer.at += 1;
            }
            lexer.at > start
        };
        if self.peek(0) == Some('0') && self.peek(1).is_some_and(|c| "xXoObB".contains(c)) {
            let radix = match self.peek(1)? {
                'x' | 'X' => 16,
                'o' | 'O' => 8,
                _ => 2,
            };
            self.at += 2;
            if !digits(self, radix) {
                return None;
            }
        } else {
            let whole = digits(self, 10);
            if self.peek(0) == Some('.') {
                self.at += 1;
                if !digits(self, 10) && !whole {
                    return None;
                }
            }
            if self.peek(0).is_some_and(|c| c == 'e' || c == 'E') {
                self.at += 1;
                if self.peek(0).is_some_and(|c| c == '+' || c == '-') {
                    self.at += 1;
                }
                if !digits(self, 10) {
                    return None;
                }
            }
            if self.peek(0).is_some_and(|c| c == 'j' || c == 'J') {
                self.at += 1;
            }
        }
        if self
            .peek(0)
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return None;
        }
        self.tokens.push(Token::Number);
        Some(())
    }

    /// The conversion and format spec of a field, after its `!` or `:`, up to the `}`. A
    /// nested `{…}` is a field of its own. Quotes, `\` and line breaks are refused, since
    /// Python versions read them differently there.
    fn format_spec(&mut self) -> Option<()> {
        loop {
            match self.peek(0)? {
                '}' => {
                    self.at += 1;
                    return Some(());
                }
                '{' => {
                    self.at += 1;
                    self.code(true)?;
                }
                '\'' | '"' | '\\' | '\n' | '#' => return None,
                _ => self.at += 1,
            }
        }
    }

    /// A string literal with `prefix`, starting at its quote.
    fn string(&mut self, prefix: &str) -> Option<()> {
        let lower = prefix.to_ascii_lowercase();
        let (raw, fields) = match lower.as_str() {
            "" | "u" | "b" => (false, false),
            "r" | "br" | "rb" => (true, false),
            "f" | "t" => (false, true),
            "fr" | "rf" | "tr" | "rt" => (true, true),
            _ => return None,
        };
        let quote = self.peek(0)?;
        let triple = self.peek(1) == Some(quote) && self.peek(2) == Some(quote);
        self.at += if triple { 3 } else { 1 };
        let mut text = String::new();
        let mut plain = lower.is_empty() || lower == "r";
        loop {
            let c = self.peek(0)?;
            if c == quote
                && (!triple || (self.peek(1) == Some(quote) && self.peek(2) == Some(quote)))
            {
                self.at += if triple { 3 } else { 1 };
                break;
            }
            match c {
                '\n' if !triple => return None,
                '\\' => {
                    plain = false;
                    let next = self.peek(1)?;
                    if fields && !raw && next == 'N' && self.peek(2) == Some('{') {
                        // `\N{NAME}` names a character; its braces start no field.
                        self.at += 3;
                        while self
                            .peek(0)
                            .is_some_and(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
                        {
                            self.at += 1;
                        }
                        if self.peek(0) != Some('}') {
                            return None;
                        }
                        self.at += 1;
                    } else if !fields || matches!(next, '\'' | '"' | '\\' | '\n') {
                        // Raw or not, a `\` keeps a quote, a `\` or a line break inside
                        // the string. In other strings it keeps any character.
                        self.at += 2;
                    } else {
                        // In an f-string, a `{` after a `\` still starts a field.
                        self.at += 1;
                    }
                }
                '{' | '}' if fields => {
                    plain = false;
                    if self.peek(1) == Some(c) {
                        self.at += 2;
                    } else if c == '{' {
                        self.at += 1;
                        // The field is code, so its names and calls go through the checks.
                        self.tokens.push(Token::Op("(".into()));
                        self.code(true)?;
                        self.tokens.push(Token::Op(")".into()));
                    } else {
                        return None;
                    }
                }
                _ => {
                    if matches!(c, '{' | '}') {
                        plain = false;
                    }
                    text.push(c);
                    self.at += 1;
                }
            }
        }
        self.tokens.push(Token::Text {
            plain: plain.then_some(text),
        });
        Some(())
    }
}

/// The files the code opens for writing, when every token passes the checks.
fn check(tokens: &[Token]) -> Option<Vec<String>> {
    let mut writes = Vec::new();
    let mut at = 0;
    while let Some(token) = tokens.get(at) {
        match token {
            Token::Name(name) if name.contains("__") || DENIED.contains(&name.as_str()) => {
                return None;
            }
            Token::Name(name) if name == "import" => {
                at = import(tokens, at)?;
                continue;
            }
            Token::Name(name) if name == "open" => {
                let (next, write) = open(tokens, at)?;
                writes.extend(write);
                at = next;
                continue;
            }
            Token::Op(op) if op == "." => match tokens.get(at + 1) {
                Some(Token::Name(name)) if !ATTRIBUTES.contains(&name.as_str()) => return None,
                Some(Token::Text { .. }) => return None,
                _ => {}
            },
            _ => {}
        }
        at += 1;
    }
    Some(writes)
}

/// `import M[, M…]` or `from M import N[, N…]`, with the `import` at `at`. Returns where
/// the statement ends.
fn import(tokens: &[Token], at: usize) -> Option<usize> {
    let from = at >= 2
        && matches!(tokens.get(at - 2), Some(Token::Name(word)) if word == "from")
        && matches!(tokens.get(at - 1), Some(Token::Name(module)) if MODULES.contains(&module.as_str()));
    // Any other token before `import` is a relative or dotted `from`, which the attribute
    // check refuses, or a plain `import`. A name before it that is not an allowed module
    // is refused here.
    if !from && at >= 2 && matches!(tokens.get(at - 2), Some(Token::Name(word)) if word == "from") {
        return None;
    }
    let allowed = if from { ATTRIBUTES } else { MODULES };
    let mut next = at + 1;
    let mut alias = false;
    loop {
        match tokens.get(next) {
            None | Some(Token::End) => return Some(next),
            Some(Token::Name(word)) if word == "as" => alias = true,
            Some(Token::Name(word)) => {
                if !alias && !allowed.contains(&word.as_str()) {
                    return None;
                }
                if alias && (word.contains("__") || DENIED.contains(&word.as_str())) {
                    return None;
                }
                alias = false;
            }
            Some(Token::Op(op)) if op == "," => alias = false,
            Some(Token::Op(op)) if from && matches!(op.as_str(), "(" | ")") => {}
            _ => return None,
        }
        next += 1;
    }
}

/// An `open(…)` call at `at`: at most a path and a mode as positional arguments, and the
/// mode and text options as keywords with literal values. Returns where the call ends and
/// the file it opens for writing, if any.
fn open(tokens: &[Token], at: usize) -> Option<(usize, Option<String>)> {
    if at > 0 && matches!(tokens.get(at - 1), Some(Token::Op(op)) if op == ".") {
        return None;
    }
    if !matches!(tokens.get(at + 1), Some(Token::Op(op)) if op == "(") {
        return None;
    }
    // Split the arguments at the commas outside inner brackets.
    let mut args: Vec<&[Token]> = Vec::new();
    let mut depth = 0usize;
    let mut start = at + 2;
    let mut end = start;
    loop {
        match tokens.get(end)? {
            Token::Op(op) if matches!(op.as_str(), "(" | "[" | "{") => depth += 1,
            Token::Op(op) if matches!(op.as_str(), ")" | "]" | "}") => {
                if depth == 0 {
                    if end > start {
                        args.push(&tokens[start..end]);
                    }
                    break;
                }
                depth -= 1;
            }
            Token::Op(op) if depth == 0 && op == "," => {
                if end == start {
                    return None;
                }
                args.push(&tokens[start..end]);
                start = end + 1;
            }
            // `*args`, `**options` or `:=` at the top level could hide the mode. A `=` is
            // allowed only right after the first name of an argument, as a keyword.
            Token::Op(op)
                if depth == 0
                    && (op.contains('*') || op.contains('='))
                    && !(op == "=" && end == start + 1) =>
            {
                return None;
            }
            Token::End => return None,
            _ => {}
        }
        end += 1;
    }
    let mut path: Option<&[Token]> = None;
    let mut mode: Option<String> = None;
    let mut keywords = false;
    for (index, arg) in args.iter().enumerate() {
        match arg {
            [Token::Name(key), Token::Op(eq), value @ ..] if eq == "=" => {
                keywords = true;
                let [Token::Text { plain: Some(text) }] = value else {
                    return None;
                };
                match key.as_str() {
                    "mode" if mode.is_none() => mode = Some(text.clone()),
                    key if OPEN_TEXT_OPTIONS.contains(&key) => {}
                    _ => return None,
                }
            }
            _ if keywords => return None,
            _ if index == 0 => path = Some(arg),
            [Token::Text { plain: Some(text) }] if index == 1 => mode = Some(text.clone()),
            _ => return None,
        }
    }
    let path = path?;
    let mode = mode.unwrap_or_else(|| "r".into());
    if mode.is_empty() || !mode.chars().all(|c| "rwxabt+".contains(c)) {
        return None;
    }
    let write = if mode.contains(['w', 'a', 'x', '+']) {
        // A written file is one plain literal, so the guard can judge it.
        let [Token::Text { plain: Some(file) }] = path else {
            return None;
        };
        if file.is_empty() || file.starts_with('~') || file.contains(['$', '\n', '\0']) {
            return None;
        }
        Some(file.clone())
    } else {
        None
    };
    // The checks go on inside the path expression.
    Some((at + 2, write))
}

#[cfg(test)]
mod tests {
    use super::{inline_python, inline_python_reads};

    fn reads(code: &str) -> bool {
        inline_python_reads(&["-I", "-c", code])
    }

    #[test]
    fn reads_plain_inspection_code() {
        for code in [
            "print(1)",
            "import json; print(json.load(open('a.json'))['x'])",
            "import json,sys\nd=json.load(sys.stdin)\nfor k,v in d.items():\n    print(f\"{k}: {v!r:>10}\")",
            "from collections import Counter\nimport re\nc=Counter(re.findall(r'\\w+', open(\"a.txt\", encoding='utf-8').read()))\nprint(c.most_common(3))",
            "import json\nwith open('a.json', 'r') as f:\n    data = json.load(f)\nprint(len(data))  # count",
            "import sys; [print(l.rstrip()) for l in open(sys.argv[1])]",
            "print(f\"{d['k']}\" if (d := {'k': 1}) else 0)",
            "import json as j; print(j.dumps({'a': [1, 2.5e-3]}, indent=2))",
            "x = '''a\nb'''; print(x.splitlines())",
            "print(open(f'out/{n}.json').read())",
        ] {
            assert!(reads(code), "{code}");
        }
    }

    #[test]
    fn refuses_code_that_can_write_or_run() {
        for code in [
            "import os; os.system('touch x')",
            "import subprocess",
            "import json.decoder",
            "from json import codecs",
            "import json; json.codecs.open('x', 'w')",
            "import collections; collections.sys.modules",
            "import sys; sys.modules['os'].system('x')",
            "__import__('os')",
            "print(().__class__.__base__)",
            "eval('1')",
            "exec('import os')",
            "compile('x', 'f', 'exec')",
            "getattr(json, 'codecs')",
            "globals()['_' + '_builtins__']",
            "breakpoint()",
            "help('modules')",
            "open('a.json', 'w' if 1 else 'r')",
            "open('a.json', m)",
            "open(*a)",
            "open(**k)",
            "open(p, mode=m)",
            "open(p, buffering=0)",
            "o = open; o('x', 'w')",
            "open('a', 'r', -1)",
            "open(f'{d}/x', 'w')",
            "open('~/x', 'w')",
            "open('a\\x', 'w')",
            "print(f'{x:'}'); open('y', 'w')",
            "print(f\"{open('x', 'w')}\")",
            "from . import x",
            "from json import *",
            "import os as json",
            "\u{ff45}val('1')",
            "g = (x for x in []); g.gi_frame",
            "print(1) \\ x",
            "print(f\"{x # }\")",
            "print(rf'\\{open(\"x\", \"w\")}')",
            "print(1..__class__)",
        ] {
            assert!(!reads(code), "{code}");
        }
        // `{x:'}'}` would end the string early in some Python versions.
        assert!(!reads("print(f\"{x:'}\")"));
    }

    #[test]
    fn names_literal_files_opened_for_writing() {
        let writes = |code: &str| inline_python(&["-I", "-c", code]);
        assert_eq!(
            writes("import json\nwith open('/s/out.json', 'w') as f: json.dump({}, f)"),
            Some(vec!["/s/out.json".to_string()])
        );
        assert_eq!(
            writes("open(r'out.txt', mode='a', encoding='utf-8').write('x')"),
            Some(vec!["out.txt".to_string()])
        );
        assert_eq!(
            writes("open('a.txt', 'r+')"),
            Some(vec!["a.txt".to_string()])
        );
        assert_eq!(writes("open(name, 'w')"), None);
        assert!(!inline_python_reads(&["-I", "-c", "open('a', 'w')"]));
    }

    #[test]
    fn needs_isolated_mode_and_the_c_form() {
        assert!(inline_python_reads(&[
            "-I", "-B", "-c", "print(1)", "a", "-x"
        ]));
        assert!(inline_python_reads(&["-B", "-I", "-c", "print(1)"]));
        for args in [
            &["-c", "print(1)"][..],
            &["-I", "-m", "json"],
            &["-I", "x.py"],
            &["-I", "-E", "-c", "print(1)"],
            &["-I", "-c"],
            &["-Ic", "print(1)"],
        ] {
            assert!(!inline_python_reads(args), "{args:?}");
        }
    }
}
