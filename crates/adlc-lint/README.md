# adlc-lint

A library for data-only lint rules. It loads sandboxed grammar bytes and rule documents. It never runs a command,
reads source files or computes a diff.

The caller supplies file bytes, changed lines and whether each file is a test. The library has no CLI and no exit
codes. The exact rules are in [contract §11.3](../../docs/contract.md#113-lint-rules).

## Use it

| Call | What it does |
|---|---|
| `Linter::load` | Checks all documents and grammars before any file runs. This is the full check. |
| `Linter::load_for` | Checks only what the supplied paths and test flags need. See below. |
| `ids()` | Returns the rule ids. |
| `lint()` | Returns a [`Report`](src/report.rs). `passes()` means no error finding. |
| `listing()` | Returns own ignores and changed findings of `listed` rules, for a review packet. Needs no grammars. |

- Advice does not fail a check.
- `known` can name rules from documents that are not loaded. Their ignores then do not count as unknown ids.
- Rule vectors run `Linter::load` on all built-in data.

`Linter::load_for` works in two parts:

- It checks the grammar-independent data of every rule. This includes document and grammar globs.
- It checks queries, captures, `same` pairs, scope kinds and nesting kinds only for the rules and grammars in use.
  It does not read unused grammar bytes.

After `load_for`, `lint` asserts that each input uses the prepared path and test selectors.

## Rule data

The [rule schema](schema/adlc.lint-1.schema.json) describes `adlc.lint/1`. The contract describes the matchers,
relations and allowed predicates in [Rule format](../../docs/contract.md#rule-format).

```json
{
  "schema": "adlc.lint/1",
  "rules": [{
    "id": "sample-call",
    "severity": "error",
    "message": "This call needs a checked argument.",
    "fix": "Check the argument before calling this function.",
    "query": "(call_expression) @finding"
  }]
}
```

Both loaders also check rules that the schema cannot express:

- A rule has exactly one matcher.
- Unknown fields fail at every level.
- Errors name the rule and the next action.
- `Linter::load` checks capture names and queries on every grammar a rule selects. `load_for` checks only the needed
  pairs.

### Ids, messages and globs

- Ids are unique lowercase slugs within one document. Different documents may use the same id.
- The engine reserves `ignore-needs-reason`, `ignore-unused` and `lint-incomplete`.
- Messages and fixes are fixed, nonempty strings. Matched text is never copied into them.
- Each document has ownership `files` globs and an ordered grammar list. The first grammar whose globs match a file
  parses it.
- Rule `files` narrows ownership. `exclude` removes paths.
- `tests` is `include` by default. The other values are `skip` and `only`.

Globs use [adlc-paths](../adlc-paths/src/glob.rs):

- `*` stays within one path component.
- `**` crosses slashes. `**/` can be empty.
- There is no brace expansion.
- A glob must be relative and nonempty. It must have no parent component.

### Matchers

| Matcher | Details |
|---|---|
| `query` | A tree-sitter query with `@finding`. Optional `grammars` selects grammar file names from the document. |
| `pattern` | A regex, or a nonempty array of regexes. Any entry may match. |
| `nesting` | `kinds`, a positive `limit` and optional `notUnder` kinds. |
| `fileName: true` | Matches the file globs. Reports at line 1. |

- Recovered parse errors do not stop query rules.
- Every entry in a `pattern` array needs the same named groups.
- A named `finding` group sets the location. Without it, the start of the full match sets it.
- A `nesting` rule reports when nesting reaches the limit.
- A node directly under a `notUnder` kind adds no depth. This keeps chained alternatives flat.
- Node kinds must exist in every selected grammar.

### Query relations

`requires` and `unless` hold objects with `relation`, `query` and optional `same`.

- A context query must capture `@context`.
- Every required relation must hold. Any matching exclusion drops the finding.
- The engine collects context matches once per rule and file.
- `inside` and `contains` include equal byte ranges.
- `before` needs both nodes under the same nearest ancestor whose kind is in the rule's `scope` list. `scope` is
  required for `before`.

`same: {"binding": "alias"}` compares the main query's `@binding` text with the context query's `@alias` text.

A relation can hold its own `unless` list of relations, one level deep.

- The engine checks a nested entry from each outer `@context` node, as if that node were the finding.
- A nested `same` maps outer context capture names to inner context capture names.
- A context node that a nested entry holds for does not count. Other context nodes still count.

- Optional captures that a match lacks do not compare equal.
- Repeated captures compare in order.

Relations give one step of syntactic flow. They are not a proof of safety. These cases need review:

- long assignment chains, other files and callbacks. Relations do not follow them.
- a preceding guard. It can match without proving which branch runs.

## Text options

| Option | Needs |
|---|---|
| `multiline`, `block`, `unlessLine` | `pattern` |
| `unlessFile` | `pattern` or `fileName` |
| `grammars` | `query` or `nesting` |
| `scope` | a `before` relation |

The loader refuses other combinations.

- Text rules use byte regexes. Regex compilation has a 1 MiB program-size limit.
- By default, patterns run on each line separately.
- `multiline: true` runs them on the whole file, with multiline anchors on. Use `(?s)` to let `.` cross lines.
- `unlessLine` drops a finding when its line matches the regex.
- `unlessFile` drops the rule in a matching file.
- Inline regex flags work in `unlessLine` and `unlessFile`.

`block` is a header regex:

- Matching covers the text after the header match and the deeper-indented lines below it. Blank lines count.
- A sibling key ends the block.
- A leading list marker does not lower the indentation of the header key.
- Line patterns still run on each line of a block. Multiline patterns run on each complete block.

`value` names a pattern group through `capture`. It can require:

- `minLength`.
- `minEntropy`, in Shannon bits per character.
- `letterAndDigit`.
- `notMatch`, a byte shape to exclude.
- `unlessSame`, with `capture`, `where` and `match`. A match is dropped when the value equals the `capture` group
  and the `where` group matches the `match` regex.

Length and entropy count characters. Invalid UTF-8 in a captured value uses replacement characters. Every pattern
must declare the group. A match without that optional group is dropped.

## Ignores

```text
// adlc-lint-ignore sample-call -- This fixture exercises the documented fallback behavior
# adlc-lint-ignore-file sample-call,other-rule -- This generated sample tests the recovery path
```

The contract gives targets, reasons and errors in [Ignores](../../docs/contract.md#ignores). This section gives the
comment marks, block closers and JSX placement.

Comment marks:

- The marks are `//`, `#`, `/*`, `<!--`, `--` and `;`.
- A mark counts at the start of a line or after whitespace.
- A block comment can also follow `{`, with optional whitespace. The `{` must start the line or follow whitespace or
  `>`.
- A mark directly after a backtick does not count. This includes a backtick before `{/*`.
- An ignore in a string can count. The review listing makes it visible.

Block closers:

- A block comment's reason ends at the first `*/`.
- A closing `-->` is also stripped.

In JSX, `{/* … */}` targets the next line, not the whole element. Put the ignore right above the flagged attribute
line. Use `/* … */` between attributes:

```tsx
const view = <div
  /* adlc-lint-ignore raw-html-prop -- This fixture checks trusted server markup */
  dangerouslySetInnerHTML={{ __html: markup }}
/>;
```

Unused ignores:

- A valid ignore that suppresses nothing produces `ignore-unused` advice.
- Only an ignore that another finding already uses can suppress unused advice.
- Unused advice alone cannot mark an ignore as used.

## Changed lines, limits and reports

The contract gives the rules in [Changed lines](../../docs/contract.md#changed-lines),
[Text-size limit](../../docs/contract.md#text-size-limit) and [Lint report](../../docs/contract.md#lint-report).

Lines and columns:

- Lines and columns are one-based. Columns count characters.
- `Input.changed: None` means every line.

Default limits:

| Limit | Default |
|---|---|
| Each parse | five seconds |
| All queries on one file | five seconds, shared |
| Text rules | 4 MiB per file |

These produce a `lint-incomplete` error at line 1 of a changed file:

- a cancelled query.
- a non-UTF-8 file that needs a syntax check.

These engine findings count when any line changed, not only line 1. A text-size finding also adds a `skipped`
entry. Its fix names splitting the file.

`Input.renamed_from` holds the source path of a pure rename and that source's test-file flag. The packs set it only
after they compare content and mode with the source on the base. They use changed-line normalization and refuse
clean-filter paths.

Report details:

- The [`adlc.lint-report/1`](schema/adlc.lint-report-1.schema.json) lists sort by path and location, then rule.
- An ignore entry holds its rules, reason, target and scope, and whether it was used.
- A path ignore from `lint.ignore` has scope `config`, line and target 0, and its `paths` globs. See
  [Path ignores](../../docs/contract.md#path-ignores).
- Findings of `listed` rules also appear in `listed`. This holds even when a valid own ignore suppresses them.

`listing()` uses the `listed` [common rules](rules/common.json):

- Blanket disable directives are errors. Named exceptions are advice. Both are listed.
- A named Rust `allow` or `expect` attribute with a `reason =` argument produces no advice and no listing entry. This
  holds inside `cfg_attr` too. The reason is visible in the diff, so reviewers read it there.
- A bare `# noqa` and a Biome `lint` suppression without a rule name are blanket directives.
- A blanket Rust allowance stays an error, even with a reason. `warnings` or `clippy::all` anywhere in the list of an
  inner `allow` makes it blanket.

## Tests

```sh
cargo test -p adlc-lint
```

- Engine tests share [one integration test binary](tests/engine/main.rs). New rule tests join this binary.
- The [TypeScript and TSX rules](../../packs/typescript/lint.json) run during static checks.
- [Their tests](tests/engine/typescript_rules.rs) read the shared [conformance vectors](../../conformance/vectors/lint).

## Limits of the built-in rules

These rules do not prove data flow. The cases below need review.

### TypeScript and TSX

- Request bindings are followed through one declaration or assignment, to a later call in the same function or
  program.
- They do not cross functions or callbacks.
- Structural descent stops after six syntax edges. This covers request expressions, wrapped path bindings and
  recursive merge calls.
- Guards are syntactic. A preceding check need not protect every branch.
- The redirect rule does not cover `ctx` receivers or sources.
- A bare `startsWith('/')` check does not validate the origin of a redirect target.
- SQL concatenation needs a string operand that holds recognizable SQL. SQL keywords split across separate strings
  are not found.

### Rust

The [Rust rules](../../packs/rust/lint.json) use the grammar of the pack.

- Shell checks need an explicit `Command::new` shell literal at the start of the receiver chain.
- Aliases, comments inside that constructor and separately built commands need review.
- The positional-argument exemption covers sh-style `-c` forms only. It does not cover command text passed with `/C`
  or `-Command`.
- The shell rule treats SCREAMING_CASE identifiers as constants. It does not inspect their definitions.
- Formatting checks do not expand macros.
- For `write!` and `writeln!`, the writer expression can have up to six top-level named tokens before the first
  string. A nested token tree counts as one token. More complex writer expressions need review.
- A safety note can span consecutive sibling line comments directly before the unsafe block.
- A block comment, or a note before other code, does not exempt the block.

### Common rules

The [common rules](rules/common.json) read text. They do not parse workflows or shell.

- A checksum command anywhere in a file exempts the downloads of that file.
- A disabled checkout credential anywhere in a file exempts its checkouts.
- Script input types and per-job permissions are not resolved.
- Package runners are checked only in workflows, actions and shell scripts.
- Credential literals in JSON need the token-format check. The named-value heuristic excludes JSON, because JSON
  cannot carry a local reasoned ignore.
- A file-name finding sits on line 1. It counts when any line of the file changed.
- A password in a URL of any scheme is an error, such as `postgres://app:value@db`. One local default is allowed: the
  host is `localhost`, `127.0.0.1` or `[::1]`, and the password equals the user name.
- A private-credential shape stays an error on a public-prefixed line, such as `NEXT_PUBLIC_`. A browser key can be
  public by design, but the rule cannot tell. Use a reasoned ignore or a path ignore when the key is meant to ship.
- Event text inside a workflow expression is an error, also inside `format()` or `toJSON()`. Passing a whole event
  object to a function, such as `toJSON(github.event.pull_request)`, is also an error.
- Blanket disable comments in a generated file are skipped only when a generated-file marker is in the first five
  lines.
- Markdown and MDX are not checked for disable comments. So `<!-- eslint-disable -->` in Markdown is not reported.

The `run-data-reference` rule checks changed lines outside `.adlc/`, and test files too. Text that only names the
folder, such as a test fixture that builds a fake run folder, uses a reasoned ignore. Do not split the path to pass
the check. Its exclusions and limits are in
[The run-data-reference rule](../../docs/contract.md#the-run-data-reference-rule).

The `test-reads-source-file` rule checks changed lines of test files. It reports a test that reads a source file,
because such a test checks the text of the code and not what the code does. Its forms and limits are in
[The test-reads-source-file rule](../../docs/contract.md#the-test-reads-source-file-rule).

The `test-names-mutation-switch` rule checks changed lines of test files. It reports a line that holds `ADLC_SWITCH_`,
the prefix of the switch that mutation builds into a copy of the code. A test that reads the switch can fail for every
mutant. See
[The test-names-mutation-switch rule](../../docs/contract.md#the-test-names-mutation-switch-rule).
