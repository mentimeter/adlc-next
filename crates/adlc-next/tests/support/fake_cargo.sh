#!/bin/sh
# A stand-in for `cargo test` for the tiny synthetic fixtures of the adlc-next
# tests. It prints libtest-shaped output for the tests in the working tree
# without building a crate. It follows pass/fail for simple assertions on the
# synthetic `answer`, `legacy`, `value` and `extra` functions, including the
# integer and arithmetic mutants that the Rust mutator makes.
if [ -d .git ]; then
  printf '%s\n' "$*" >> .git/fake-cargo-calls 2>/dev/null || true
fi
if [ -f .git/fake-cargo-output ]; then
  cat .git/fake-cargo-output
  if [ -f .git/fake-cargo-exit ]; then
    exit "$(cat .git/fake-cargo-exit)"
  fi
  exit 0
fi
exec awk '
function trim(s) {
  gsub(/^[ \t\r\n]+/, "", s)
  gsub(/[ \t\r\n;]+$/, "", s)
  return s
}
function readfile(path,   line, out) {
  out = ""
  while ((getline line < path) > 0) out = out line "\n"
  close(path)
  return out
}
function strip_comments(text) {
  gsub(/\/\/[^\n]*/, "", text)
  return text
}
function num_of(s) {
  s = trim(s)
  if (s == "true" || s == "false") return s
  while (s ~ /^\(.*\)$/) s = substr(s, 2, length(s) - 2)
  if (s ~ /^"[0-9]+"\.parse\(\)\.unwrap\(\)$/) {
    gsub(/[^0-9]/, "", s)
    return s + 0
  }
  if (s ~ /^[0-9]+$/) return s + 0
  if (s ~ /^-[0-9]+$/) return (substr(s, 2) + 0) * -1
  if (s == "u8::MAX") return 255
  if (s == "u16::MAX") return 65535
  if (s == "u32::MAX") return 4294967295
  if (s == "u32::MIN") return 0
  if (s == "i32::MAX") return 2147483647
  if (s == "i32::MIN") return -2147483648
  if (s in consts) return consts[s]
  if (s in fns) return fns[s]
  if (s ~ /^Default::default\(\)$/ || s ~ /default\(\)/) return 0
  # Simple binary arithmetic.
  for (i = 1; i <= length(s); i++) {
    c = substr(s, i, 1)
    if (c == "+" || c == "-" || c == "*" || c == "/") {
      a = trim(substr(s, 1, i - 1)); b = trim(substr(s, i + 1))
      if (a ~ /^[0-9]+$/ && b ~ /^[0-9]+$/) {
        a += 0; b += 0
        if (c == "+") return a + b
        if (c == "-") return a - b
        if (c == "*") return a * b
        if (b != 0 && a % b == 0) return a / b
      }
    }
  }
  return "unknown"
}
function last_ident(s,   i, c) {
  sub(/[ \t]+$/, "", s)
  for (i = length(s); i >= 1; i--) {
    c = substr(s, i, 1)
    if (!(c ~ /[A-Za-z0-9_]/)) break
  }
  return substr(s, i + 1)
}
function load_functions(text,   p, rest, name, q, b, depth, i, c, end, body) {
  text = strip_comments(text)
  gsub(/[\r\n]+/, " ", text)
  # Constants.
  rest = text
  while ((p = index(rest, "const ")) > 0) {
    rest = substr(rest, p + 6)
    name = last_ident(substr(rest, 1, index(rest, ":") - 1))
    eq = index(rest, "=")
    if (eq == 0) continue
    value = trim(substr(rest, eq + 1, index(substr(rest, eq + 1), ";") - 1))
    consts[name] = num_of(value)
    rest = substr(rest, eq + 1)
  }
  rest = text
  while ((p = index(rest, "fn ")) > 0) {
    rest = substr(rest, p + 3)
    q = index(rest, "(")
    if (q == 0) break
    name = substr(rest, 1, q - 1)
    gsub(/[^A-Za-z0-9_]/, "", name)
    after = substr(rest, q)
    b = index(after, "{")
    if (b == 0) break
    depth = 0; end = 0
    for (i = b; i <= length(after); i++) {
      c = substr(after, i, 1)
      if (c == "{") depth++
      else if (c == "}") {
        depth--
        if (depth == 0) { end = i; break }
      }
    }
    if (end == 0) break
    body = substr(after, b + 1, end - b - 1)
    fns[name] = num_of(body)
    rest = substr(after, end + 1)
  }
}
function eval_side(side, basedir,   s, p, q, rest, rel, text, lit, name, i) {
  s = trim(side)
  if ((p = index(s, "include_str!(")) > 0) {
    rest = substr(s, p + 13)
    q = index(rest, "\"")
    if (q > 0) {
      rest = substr(rest, q + 1)
      rel = substr(rest, 1, index(rest, "\"") - 1)
      text = readfile(basedir "/" rel)
      gsub(/\n$/, "", text)
      return "S\"" text "\""
    }
  }
  if (s == "true" || s == "false") return s
  if (s ~ /^".*"$/) {
    # Unescape \n and \" in a test string literal.
    gsub(/\\n/, "\n", s)
    gsub(/\\"/, "\"", s)
    return "S" s
  }
  if (index(s, "()") > 0) {
    name = last_ident(substr(s, 1, index(s, "()") - 1))
    if (name in fns) return fns[name]
    return "compile"
  }
  return num_of(s)
}
function eval_condition(cond, basedir,   p, op, left, right, l, r, i, c, bare, negated) {
  cond = trim(cond)
  while (substr(cond, 1, 1) == "!") {
    cond = trim(substr(cond, 2))
    negated = !negated
  }
  bare = "unknown"
  if (cond == "true") bare = 1
  else if (cond == "false") bare = 0
  else if (cond !~ /<=|>=|==|!=|<|>/) {
    l = eval_side(cond, basedir)
    if (l == "true" || l == 1) bare = 1
    else if (l == "false" || l == 0) bare = 0
    else if (l == "compile") bare = "compile"
  }
  if (bare != "unknown") {
    if (bare == "compile") return bare
    return negated ? !bare : bare
  }
  op = ""; at = 0
  for (i = 1; i <= length(cond); i++) {
    c = substr(cond, i, 2)
    if (substr(cond, i, 2) == "<=" || substr(cond, i, 2) == ">=" || substr(cond, i, 2) == "==" || substr(cond, i, 2) == "!=") {
      op = substr(cond, i, 2); at = i; break
    }
    if ((c = substr(cond, i, 1)) == "<" || c == ">") { op = c; at = i; break }
  }
  if (at == 0) return "unknown"
  l = eval_side(substr(cond, 1, at - 1), basedir)
  r = eval_side(substr(cond, at + length(op)), basedir)
  if (l == "compile" || r == "compile") return "compile"
  if (l == "unknown" || r == "unknown") return "unknown"
  if (l ~ /^S/ && r ~ /^S/) {
    if (op == "==") return substr(l, 2) == substr(r, 2)
    if (op == "!=") return substr(l, 2) != substr(r, 2)
    return "unknown"
  }
  l += 0; r += 0
  if (op == "<=") bare = l <= r
  else if (op == ">=") bare = l >= r
  else if (op == "==") bare = l == r
  else if (op == "!=") bare = l != r
  else if (op == "<") bare = l < r
  else if (op == ">") bare = l > r
  else return "unknown"
  return negated ? !bare : bare
}
function eval_body(body, basedir,   b, p, rest, j, c, depth, split_at, end, left, right, v, cond, r) {
  b = body
  gsub(/[ \t\r\n]+/, " ", b)
  if (index(b, "flaky-once")) {
    if (system("test -f flaky-once") == 0) return "ok"
    system("touch flaky-once")
    return "fail"
  }
  if (index(b, "flips-armed")) {
    if (system("test -f target/flips-armed") == 0) {
      system("rm -f target/flips-armed")
      return "fail"
    }
    return "ok"
  }
  if (index(b, "panic!")) return "fail"
  for (;;) {
    p = index(b, "assert_eq!(")
    if (p == 0) break
    rest = substr(b, p + 11)
    depth = 1; split_at = 0; end = 0
    for (j = 1; j <= length(rest); j++) {
      c = substr(rest, j, 1)
      if (c == "(" || c == "[" || c == "{") depth++
      else if (c == ")" || c == "]" || c == "}") {
        depth--
        if (depth == 0) { end = j; break }
      } else if (c == "," && depth == 1 && split_at == 0) split_at = j
    }
    if (end == 0 || split_at == 0) { b = rest; continue }
    left = eval_side(substr(rest, 1, split_at - 1), basedir)
    right = eval_side(substr(rest, split_at + 1, end - split_at - 1), basedir)
    b = substr(rest, end + 1)
    if (left == "compile" || right == "compile") return "fail"
    if (left == "unknown" || right == "unknown") continue
    if (left ~ /^S/ && right ~ /^S/) {
      if (left != right) return "fail"
    } else if (left != right) return "fail"
  }
  for (;;) {
    p = index(b, "assert_ne!(")
    if (p == 0) break
    rest = substr(b, p + 11)
    depth = 1; split_at = 0; end = 0
    for (j = 1; j <= length(rest); j++) {
      c = substr(rest, j, 1)
      if (c == "(" || c == "[" || c == "{") depth++
      else if (c == ")" || c == "]" || c == "}") {
        depth--
        if (depth == 0) { end = j; break }
      } else if (c == "," && depth == 1 && split_at == 0) split_at = j
    }
    if (end == 0 || split_at == 0) { b = rest; continue }
    left = eval_side(substr(rest, 1, split_at - 1), basedir)
    right = eval_side(substr(rest, split_at + 1, end - split_at - 1), basedir)
    b = substr(rest, end + 1)
    if (left == "compile" || right == "compile") return "fail"
    if (left == "unknown" || right == "unknown") continue
    if (left == right) return "fail"
  }
  for (;;) {
    p = index(b, "assert!(")
    if (p == 0) break
    rest = substr(b, p + 8)
    depth = 1; end = 0
    for (j = 1; j <= length(rest); j++) {
      c = substr(rest, j, 1)
      if (c == "(" || c == "[" || c == "{") depth++
      else if (c == ")" || c == "]" || c == "}") {
        depth--
        if (depth == 0) { end = j; break }
      }
    }
    if (end == 0) { b = rest; continue }
    cond = substr(rest, 1, end - 1)
    b = substr(rest, end + 1)
    r = eval_condition(cond, basedir)
    if (r == "compile" || r == 0) return "fail"
  }
  return "ok"
}
function parse_tests(path, basedir,   text, p, after, fnpos, prefix, ignored, rest, name, q, b, i, c, depth, end, body, status, idx) {
  text = readfile(path)
  if (text ~ /fn broken\( \{/ || text ~ /not valid rust/ || text ~ /compile_error!/) {
    compile_fail = 1
    return
  }
  text = strip_comments(text)
  idx = 0
  for (;;) {
    p = index(substr(text, idx + 1), "#[test]")
    if (p == 0) break
    p = idx + p
    after = substr(text, p + 7)
    fnpos = index(after, "fn ")
    if (fnpos == 0) break
    prefix = substr(after, 1, fnpos - 1)
    ignored = (index(prefix, "#[ignore") > 0)
    rest = substr(after, fnpos + 3)
    q = index(rest, "(")
    if (q == 0) break
    name = trim(substr(rest, 1, q - 1))
    after = substr(rest, q)
    b = index(after, "{")
    if (b == 0) { idx = p + 7 + fnpos; continue }
    depth = 0; end = 0
    for (i = b; i <= length(after); i++) {
      c = substr(after, i, 1)
      if (c == "{") depth++
      else if (c == "}") {
        depth--
        if (depth == 0) { end = i; break }
      }
    }
    if (end == 0) break
    body = substr(after, b + 1, end - b - 1)
    if (ignored) status = "ignored"
    else status = eval_body(body, basedir)
    test_name[ntests] = name
    test_status[ntests] = status
    ntests++
    idx = p + fnpos + q + end + 7
  }
}
function match_filter(name,   i) {
  if (exact) {
    if (exact_count == 0) return 1
    for (i = 1; i <= exact_count; i++) {
      if (name == exact_names[i]) return 1
      # Core narrows module tests by full name; accept a suffix match.
      if (length(name) < length(exact_names[i]) && substr(exact_names[i], length(exact_names[i]) - length(name) + 1) == name) return 1
    }
    return 0
  }
  if (positional != "" && index(name, positional) == 0) return 0
  return 1
}
function run_target(path, header, target_name,   i, passed, failed, ignored, statuses, names, total, printed, status, summary) {
  ntests = 0
  split("", test_name)
  split("", test_status)
  parse_tests(path, basedir_of(path))
  if (compile_fail) return -1
  passed = 0; failed = 0; ignored = 0; total = 0
  for (i = 0; i < ntests; i++) {
    if (!match_filter(test_name[i])) continue
    total++
    if (test_status[i] == "ok") passed++
    else if (test_status[i] == "ignored") ignored++
    else failed++
  }
  printf "     Running %s (target/debug/deps/%s-0000000000000000)\n\n", header, target_name
  if (total == 1) printf "running 1 test\n"
  else printf "running %d tests\n", total
  for (i = 0; i < ntests; i++) {
    if (!match_filter(test_name[i])) continue
    status = test_status[i]
    if (status == "ok") printf "test %s ... ok\n", test_name[i]
    else if (status == "ignored") printf "test %s ... ignored\n", test_name[i]
    else printf "test %s ... FAILED\n", test_name[i]
  }
  if (failed == 0) {
    printf "\ntest result: ok. %d passed; 0 failed; %d ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n", passed, ignored
    return 0
  }
  printf "\nfailures:\n\n"
  for (i = 0; i < ntests; i++) {
    if (!match_filter(test_name[i])) continue
    if (test_status[i] == "ok" || test_status[i] == "ignored") continue
    printf "---- %s stdout ----\nthread \047%s\047 panicked at \047synthetic assertion failed\047\n\n", test_name[i], test_name[i]
  }
  printf "failures:\n"
  for (i = 0; i < ntests; i++) {
    if (!match_filter(test_name[i])) continue
    if (test_status[i] == "ok" || test_status[i] == "ignored") continue
    printf "    %s\n", test_name[i]
  }
  printf "\ntest result: FAILED. %d passed; %d failed; %d ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n", passed, failed, ignored
  printf "error: test failed, to rerun pass `--test %s`\n", target_name
  return 1
}
function basedir_of(path,   i, out) {
  for (i = length(path); i >= 1; i--) if (substr(path, i, 1) == "/") return substr(path, 1, i - 1)
  return "."
}
function has_target(name,   t) {
  if (target_count == 0) return 1
  for (t = 1; t <= target_count; t++) if (targets[t] == name) return 1
  return 0
}
BEGIN {
  target_count = 0; lib_only = 0; exact = 0; exact_count = 0; positional = ""; no_fail_fast = 0; saw_test = 0; saw_check = 0; no_run = 0
  after_sep = 0
  for (i = 1; i < ARGC; i++) {
    arg = ARGV[i]
    if (after_sep) {
      if (arg == "--exact") exact = 1
      else if (arg ~ /^-/) { }
      else exact_names[++exact_count] = arg
      continue
    }
    if (arg == "test") { saw_test = 1; continue }
    if (arg == "check" || arg == "build") { saw_check = 1; continue }
    if (arg == "--no-run") { no_run = 1; continue }
    if (arg == "--") { after_sep = 1; continue }
    if (arg == "--test") {
      i++
      if (i >= ARGC) { print "error: a value is required for \047--test <NAME>\047" > "/dev/stderr"; exit 101 }
      targets[++target_count] = ARGV[i]
      continue
    }
    if (arg ~ /^--test=/) { targets[++target_count] = substr(arg, 8); continue }
    if (arg == "--no-fail-fast") { no_fail_fast = 1; continue }
    if (arg == "--lib") { lib_only = 1; continue }
    if (arg == "--exact") { exact = 1; continue }
    if (arg == "--offline" || arg == "--quiet" || arg == "-q" || arg == "--workspace" || arg == "--all-targets" || arg == "--all-features" || arg == "--release" || arg == "--nocapture" || arg == "--no-capture") continue
    if (arg == "-p" || arg == "--package" || arg == "--manifest-path" || arg == "--features" || arg == "--profile" || arg == "--target" || arg == "--jobs" || arg == "-j" || arg == "--color" || arg == "--message-format" || arg == "--test-name-pattern") { i++; continue }
    if (arg ~ /^-/) {
      printf "error: unexpected argument \047-%s\047 found\n", substr(arg, 2) > "/dev/stderr"
      exit 101
    }
    if (saw_test && positional == "") positional = arg
  }
  if (!saw_test && !saw_check) {
    print "error: only `cargo test` and `cargo check` are supported by this stand-in" > "/dev/stderr"
    exit 101
  }
  if (saw_check) {
    print "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.01s" > "/dev/stderr"
    exit 0
  }
  if (no_run) {
    print "    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.01s" > "/dev/stderr"
    exit 0
  }
  for (t = 1; t <= target_count; t++) {
    if (!(getline line < ("tests/" targets[t] ".rs")) > 0) {
      printf "error: no test target named `%s` in default-run packages\n", targets[t] > "/dev/stderr"
      exit 101
    }
    close("tests/" targets[t] ".rs")
  }
  # Read source files.
  cmd = "find src -name \"*.rs\" -type f 2>/dev/null"
  while ((cmd | getline path) > 0) {
    load_functions(readfile(path))
  }
  close(cmd)
  # Read test files: lib first, then integration targets.
  failed_targets = 0; closing = ""; compile_fail = 0
  if (target_count == 0) {
    cmd = "for f in tests/*.rs; do [ -f \"$f\" ] && printf \"%s\\n\" \"$f\"; done | sort"
    while ((cmd | getline path) > 0) files[++nfiles] = path
    close(cmd)
    if (!lib_only) {
      rc = run_target("src/lib.rs", "unittests src/lib.rs", "synthetic_answer")
      if (rc == -1) compile_fail = 1
      else if (rc == 1) {
        failed_targets++; closing = closing "    `--test synthetic_answer`\n"
        if (!no_fail_fast) exit 101
      }
    }
  } else {
    for (t = 1; t <= target_count; t++) files[++nfiles] = "tests/" targets[t] ".rs"
  }
  for (f = 1; f <= nfiles; f++) {
    path = files[f]
    name = path
    sub(/^tests\//, "", name)
    sub(/\.rs$/, "", name)
    if (target_count > 0 && !has_target(name)) continue
    rc = run_target(path, path, name)
    if (rc == -1) { compile_fail = 1; break }
    if (rc == 1) {
      failed_targets++
      closing = closing "    `--test " name "`\n"
      if (!no_fail_fast) exit 101
    }
  }
  if (compile_fail) {
    print "error: could not compile `synthetic-answer` (test) due to 1 previous error" > "/dev/stderr"
    exit 101
  }
  if (failed_targets > 0) {
    if (!no_fail_fast) exit 101
    printf "error: %d target%s failed:\n%s", failed_targets, (failed_targets == 1 ? "" : "s"), closing
    exit 101
  }
  exit 0
}
' "$@"
