//! Read-only inline interpreter code: `python3 -I -c CODE` and `node -e CODE`
//! (contract section 8, "Read-only inline code").
//!
//! This is a heuristic, not a proof. It reads the text of the code for tokens that write
//! files, run programs, load other modules or reach the interpreter's internals, and it
//! refuses the code when it finds one. Code that is built to hide such a token can pass.
//! A shell redirect around the call still goes through the normal write checks.

/// Modules that Python code may import. None of them writes a file or runs a program
/// from its own functions.
const PYTHON_MODULES: &[&str] = &[
    "json",
    "sys",
    "re",
    "collections",
    "itertools",
    "math",
    "string",
    "textwrap",
    "csv",
    "statistics",
    "datetime",
    "time",
    "functools",
    "operator",
    "base64",
    "hashlib",
    "difflib",
    "fnmatch",
    "shlex",
    "html",
    "unicodedata",
    "typing",
    "decimal",
    "fractions",
    "heapq",
    "bisect",
    "copy",
    "enum",
    "dataclasses",
    "glob",
];

/// Words that may not appear anywhere in Python code, strings included.
const PYTHON_WORDS: &[&str] = &[
    "os",
    "posix",
    "posixpath",
    "nt",
    "ntpath",
    "genericpath",
    "subprocess",
    "shutil",
    "pathlib",
    "Path",
    "PurePath",
    "exec",
    "eval",
    "compile",
    "socket",
    "getattr",
    "setattr",
    "delattr",
    "globals",
    "locals",
    "vars",
    "dir",
    "importlib",
    "import_module",
    "builtins",
    "ctypes",
    "pty",
    "signal",
    "multiprocessing",
    "threading",
    "asyncio",
    "tempfile",
    "pickle",
    "marshal",
    "codecs",
    "io",
    "fileinput",
    "logging",
    "sqlite3",
    "shelve",
    "dbm",
    "zipfile",
    "tarfile",
    "gzip",
    "bz2",
    "lzma",
    "mmap",
    "runpy",
    "code",
    "site",
    "sysconfig",
    "platform",
    "webbrowser",
    "urllib",
    "http",
    "ftplib",
    "smtplib",
    "requests",
    "breakpoint",
    "help",
    "write_text",
    "write_bytes",
    "touch",
    "mkdir",
    "makedirs",
    "unlink",
    "rmdir",
    "rename",
    "symlink_to",
    "hardlink_to",
    "chmod",
    "truncate",
    "system",
    "popen",
    "spawn",
    "fork",
    "execv",
    "startfile",
];

/// Words that may not appear in Python code outside a plain string. They reach other
/// classes and raw file objects: `type(x)(...)` builds any class of an object, and
/// `x.buffer.raw` is a file object that can be reopened. A key such as `d['type']` is a
/// string and passes.
const PYTHON_CODE_WORDS: &[&str] = &[
    "type", "case", "raw", "buffer", "fileno", "detach", "super", "mro", "bases",
];

/// `code` with the text of every plain string replaced by spaces. An f-string keeps its
/// text, as it holds code.
fn without_strings(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut out = String::with_capacity(code.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '\'' || c == '"' {
            // The prefix letters just written, such as `f` or `rb`.
            let prefix: String = out
                .chars()
                .rev()
                .take_while(|p| p.is_ascii_alphabetic())
                .collect();
            let fstring = prefix.chars().any(|p| p == 'f' || p == 'F');
            let triple = chars.get(at + 1) == Some(&c) && chars.get(at + 2) == Some(&c);
            let width = if triple { 3 } else { 1 };
            let mut end = at + width;
            while end < chars.len() {
                if chars[end] == '\\' {
                    end += 2;
                } else if chars[end] == c
                    && (!triple
                        || (chars.get(end + 1) == Some(&c) && chars.get(end + 2) == Some(&c)))
                {
                    break;
                } else {
                    end += 1;
                }
            }
            let end = (end + width).min(chars.len());
            for &inside in &chars[at..end] {
                out.push(if fstring || inside == '\n' {
                    inside
                } else {
                    ' '
                });
            }
            at = end;
        } else {
            out.push(c);
            at += 1;
        }
    }
    out
}

/// The attributes of `sys` that Python code may use.
const SYS_ATTRIBUTES: &[&str] = &[
    "argv", "stdin", "stdout", "stderr", "exit", "version", "maxsize",
];

/// The longest code that either interpreter form reads.
const MAX_CODE: usize = 8000;

fn identifier_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The identifier words of `text` with their byte offsets.
fn words(text: &str) -> Vec<(usize, &str)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if identifier_byte(bytes[at]) && !bytes[at].is_ascii_digit() {
            let start = at;
            while at < bytes.len() && identifier_byte(bytes[at]) {
                at += 1;
            }
            // A word that sits inside a number, such as `0x1f`, is not a name.
            if start == 0 || !bytes[start - 1].is_ascii_digit() {
                found.push((start, &text[start..at]));
            }
        } else {
            at += 1;
        }
    }
    found
}

/// The text after the `(` that follows `from` in `text`, up to its matching `)`, when
/// the call has exactly one positional argument and no keyword.
fn single_argument(text: &str, from: usize) -> bool {
    let rest = text[from..].trim_start();
    let Some(rest) = rest.strip_prefix('(') else {
        return false;
    };
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    let mut argument = false;
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' {
                chars.next();
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                argument = true;
            }
            '(' | '[' | '{' => {
                depth += 1;
                argument = true;
            }
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return argument;
                }
            }
            // A keyword, a tuple, or a starred argument can hide a mode.
            ',' | '=' | '*' if depth == 1 => return false,
            c if !c.is_whitespace() => argument = true,
            _ => {}
        }
    }
    false
}

/// Whether Python `code` passes the read-only reading.
pub(super) fn python_code_reads(code: &str) -> bool {
    if code.len() > MAX_CODE || code.contains('\0') {
        return false;
    }
    // Every `import` is its own statement of an allowed module.
    let mut imports = 0;
    for statement in code.split(['\n', ';']) {
        let statement = statement.trim();
        let modules: Vec<&str> = if let Some(list) = statement.strip_prefix("import ") {
            list.split(',')
                .map(|item| item.split_whitespace().next().unwrap_or(""))
                .collect()
        } else if let Some(rest) = statement.strip_prefix("from ") {
            let Some((module, _)) = rest.split_once(" import ") else {
                return false;
            };
            // `from sys import modules` hands out the module table without the `sys.` form.
            if module.trim() == "sys" {
                return false;
            }
            vec![module.trim()]
        } else {
            continue;
        };
        imports += 1;
        // An alias hides the name from the `sys` check below.
        if statement.split_whitespace().any(|word| word == "as") {
            return false;
        }
        if !modules.iter().all(|module| PYTHON_MODULES.contains(module)) {
            return false;
        }
    }
    let all = words(code);
    if all.iter().filter(|(_, word)| *word == "import").count() != imports {
        return false;
    }
    let bare = without_strings(code);
    for (at, word) in words(&bare) {
        // `re.match(...)` is a call; a `match` statement destructures attributes.
        if PYTHON_CODE_WORDS.contains(&word)
            || (word == "match" && !bare[..at].trim_end().ends_with('.'))
        {
            return false;
        }
    }
    for (at, word) in &all {
        let word = *word;
        // Names that start with `_` reach the interpreter's internals. A lone `_` is fine.
        if word.starts_with('_') && word != "_" {
            return false;
        }
        if PYTHON_WORDS.contains(&word) {
            return false;
        }
        let after = *at + word.len();
        if word == "sys" {
            let attribute = code[after..].strip_prefix('.').map(|rest| {
                let end = rest
                    .bytes()
                    .position(|b| !identifier_byte(b))
                    .unwrap_or(rest.len());
                &rest[..end]
            });
            let line_start = code[..*at].rfind(['\n', ';']).map_or(0, |i| i + 1);
            let prefix = code[line_start..*at].trim_start();
            let in_import = prefix.starts_with("import ");
            if !in_import && !attribute.is_some_and(|name| SYS_ATTRIBUTES.contains(&name)) {
                return false;
            }
        }
        if word == "open" {
            let attribute = code[..*at].trim_end().ends_with('.');
            if attribute || !single_argument(code, after) {
                return false;
            }
        }
    }
    true
}

/// Whether the arguments after `python3` are `-I [-B] -c CODE [ARGS]` with code that
/// passes [`python_code_reads`].
pub(super) fn python_inline_reads(args: &[&str]) -> bool {
    let mut at = 0;
    let mut isolated = false;
    loop {
        match args.get(at) {
            Some(&"-I") => isolated = true,
            Some(&"-B") => {}
            Some(&"-c") => break,
            _ => return false,
        }
        at += 1;
    }
    isolated && args.get(at + 1).is_some_and(|code| python_code_reads(code))
}

/// The attributes of `process` that Node code may use.
const PROCESS_ATTRIBUTES: &[&str] = &[
    "argv", "stdin", "stdout", "stderr", "exit", "exitCode", "version", "platform",
];

/// Built-in modules that Node code may load. None writes a file or runs a program.
const NODE_BUILTINS: &[&str] = &[
    "util",
    "path",
    "url",
    "querystring",
    "assert",
    "string_decoder",
    "buffer",
    "events",
];

/// Words that may not appear in Node code.
const NODE_WORDS: &[&str] = &[
    "fs",
    "child_process",
    "cluster",
    "worker_threads",
    "vm",
    "os",
    "net",
    "dgram",
    "http",
    "https",
    "http2",
    "tls",
    "dns",
    "repl",
    "inspector",
    "module",
    "import",
    "eval",
    "Function",
    "AsyncFunction",
    "GeneratorFunction",
    "constructor",
    "prototype",
    "binding",
    "dlopen",
    "mainModule",
    "global",
    "globalThis",
    "this",
    "Reflect",
    "Proxy",
    "WebAssembly",
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "Deno",
    "Bun",
    "env",
    "setuid",
    "kill",
    "abort",
    "chdir",
    "umask",
    "openSync",
    "writeFileSync",
    "appendFileSync",
];

/// Whether Node `code` passes the read-only reading.
pub(super) fn node_code_reads(code: &str) -> bool {
    if code.len() > MAX_CODE || code.contains('\0') || code.contains('`') {
        return false;
    }
    let all = words(code);
    for (at, word) in &all {
        let word = *word;
        if word.starts_with("__") || NODE_WORDS.contains(&word) {
            return false;
        }
        let after = *at + word.len();
        if word == "process" {
            let attribute = code[after..].strip_prefix('.').map(|rest| {
                let end = rest
                    .bytes()
                    .position(|b| !identifier_byte(b))
                    .unwrap_or(rest.len());
                &rest[..end]
            });
            if !attribute.is_some_and(|name| PROCESS_ATTRIBUTES.contains(&name)) {
                return false;
            }
        }
        if word == "require" {
            let rest = code[after..].trim_start();
            let Some(rest) = rest.strip_prefix('(') else {
                return false;
            };
            let rest = rest.trim_start();
            let Some(quote) = rest.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
                return false;
            };
            let Some((name, tail)) = rest[1..].split_once(quote) else {
                return false;
            };
            let name = name.strip_prefix("node:").unwrap_or(name);
            if !NODE_BUILTINS.contains(&name) || !tail.trim_start().starts_with(')') {
                return false;
            }
        }
    }
    true
}

/// Whether the arguments after `node` are `-e CODE` or `-p CODE` (or the long forms)
/// with code that passes [`node_code_reads`], and then only plain arguments.
pub(super) fn node_inline_reads(args: &[&str]) -> bool {
    matches!(args.first(), Some(&("-e" | "--eval" | "-p" | "--print")))
        && args.get(1).is_some_and(|code| node_code_reads(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_reads_pass() {
        for code in [
            "print(1)",
            "import json,sys;print(json.load(sys.stdin))",
            "import json\nd=json.load(open(sys.argv[1]))\nprint(d['a'])",
            "import re, sys\nfor line in sys.stdin: print(re.sub('a','b',line.strip()))",
            "from collections import Counter\nprint(Counter('aab'))",
            "print(sum(x for _ in range(3) for x in [1]))",
            "print(open('a.txt').read().replace('a','b'))",
            "import re,json\nd=json.load(open('a.json'))\nprint(d['type'], re.match('a','a'))",
            "print('type raw buffer case', \"match\")",
        ] {
            assert!(python_inline_reads(&["-I", "-c", code]), "{code}");
        }
    }

    #[test]
    fn python_writes_and_escapes_stay_out() {
        for code in [
            "open('a','w').write('x')",
            "open('a', 'w')",
            "open(f, mode='w')",
            "o=open\no('a','w')",
            "import os",
            "import os\nos.remove('a')",
            "import subprocess",
            "__import__('os')",
            "import json;json.codecs.open('a','w')",
            "import shlex;shlex.os.system('x')",
            "import pathlib",
            "from pathlib import Path\nPath('a').write_text('x')",
            "print(sys.modules)",
            "import sys;sys.modules['os']",
            "exec('1')",
            "eval('1')",
            "getattr(x,'y')",
            "x=1\nimport socket",
            "import json\nif 1: import os",
            "print(().__class__)",
            "import urllib.request",
            "import io",
            "open(*['tests/protected.rs', 'w']).write('x')",
            "open(**{'file': 'a', 'mode': 'w'})",
            "from sys import modules as m\nm['o'+'s'].remove('tests/protected.rs')",
            "from sys import modules\nmodules['os']",
            "import sys as m\nm.modules",
            "from re import sys as m\nm.modules",
            "from re import sys\nsys.modules",
            "import sys\nmatch sys.stdin:\n    case object(buffer=object(raw=stream)):\n        print(type(stream))",
            "import sys;type(sys.stdout.buffer.raw)('a','wb')",
            "t=type\nt(1)",
            "print(f\"{type(1)}\")",
            "import sys;sys.stdout.buffer.write(b'x')",
        ] {
            assert!(!python_inline_reads(&["-I", "-c", code]), "{code}");
        }
        assert!(!python_inline_reads(&["-c", "print(1)"]));
        assert!(!python_inline_reads(&["-I", "-m", "json.tool"]));
        assert!(!python_inline_reads(&["-I", "-c"]));
    }

    #[test]
    fn node_reads_pass() {
        for code in [
            "console.log(1)",
            "let t='';process.stdin.on('data',d=>t+=d).on('end',()=>console.log(JSON.parse(t).a))",
            "const p=require('path');console.log(p.basename('a/b'))",
            "console.log(process.argv[1])",
        ] {
            assert!(node_inline_reads(&["-e", code]), "{code}");
        }
    }

    #[test]
    fn node_writes_and_escapes_stay_out() {
        for code in [
            "require('fs').writeFileSync('a','x')",
            "const fs=require('fs')",
            "require('child_process').execSync('x')",
            "require(x)",
            "process.binding('fs')",
            "process.env.HOME",
            "eval('1')",
            "[].constructor.constructor('return 1')()",
            "new Function('1')",
            "import('fs')",
            "globalThis.process",
            "this.process",
            "process.mainModule",
        ] {
            assert!(!node_inline_reads(&["-e", code]), "{code}");
        }
        assert!(!node_inline_reads(&["script.js"]));
        assert!(!node_inline_reads(&["-e"]));
    }
}
