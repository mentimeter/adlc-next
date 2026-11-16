# adlc-lint

A library for data-only lint rules. It loads sandboxed grammar bytes and rule
documents. It never runs a command, reads source files or computes a diff. Its
caller supplies file bytes, changed lines and whether each file is a test.

`Linter::load` checks the documents before any file runs. `ids()` returns their
rule ids. `lint()` returns a [`Report`](src/report.rs); `passes()` means no error
finding. Advice does not fail a check. `known` can also name rules from documents
that are not loaded, so their ignores are not treated as unknown ids.

`Linter::load_for` checks grammar-independent data for every rule, including
document and grammar globs. It loads grammar bytes and checks queries, captures,
`same` pairs, scope kinds and nesting kinds only for the rules and grammars the
supplied paths and test flags need. It does not read unused grammar bytes.
`Linter::load` remains the full check; rule vectors run it on all built-in data.
`lint` asserts that later inputs use prepared path/test selectors.

## Rule data

The [rule schema](schema/adlc.lint-1.schema.json) describes `adlc.lint/1`.
Both loaders check grammar-independent constraints the schema cannot express,
including exactly one matcher. `Linter::load` also checks valid capture names and
queries on every grammar a rule selects; `load_for` checks only the needed pairs.
Unknown fields fail at every level. Errors name the rule and the next action.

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

Ids are unique lowercase slugs within one document. Different documents may use
the same id. The engine reserves `ignore-needs-reason`, `ignore-unused` and
`lint-incomplete`. Messages and fixes are fixed, nonempty strings. Matched text
is never copied into them.

Each document has ownership `files` globs and an ordered grammar list. The first
grammar whose globs match a file parses it. Rule `files` narrows ownership;
`exclude` removes paths. Globs use [adlc-paths](../adlc-paths/src/glob.rs): `*`
stays within a path component, `**` crosses slashes and `**/` can be empty.
There is no brace expansion. Globs must be relative, nonempty and contain no
parent component. `tests` is `include` by default, or `skip` or `only`.

Each rule chooses one matcher:

- `query`: a tree-sitter query with `@finding`. Optional `grammars` selects
  grammar file names from the document. Recovered parse errors do not stop rules.
- `pattern`: a regex or a nonempty array of regexes. Every entry in an array
  needs the same named groups. Any entry may match. A named `finding` group sets
  the location; otherwise the full match start does.
- `nesting`: `kinds`, a positive `limit`, and optional `notUnder` kinds. Report
  when nesting reaches the limit. A node directly under a `notUnder` kind does
  not add depth; this keeps chained alternatives flat.
- `fileName: true`: match the file globs and report at line 1.

Node kinds must exist in every selected grammar. Queries may use only these
text predicates: `eq?`, `not-eq?`, `any-eq?`, `any-not-eq?`, `match?`,
`not-match?`, `any-match?`, `any-not-match?`, `any-of?`, `not-any-of?`.
Property settings, property tests and general predicates are refused.

## Query relations

`requires` and `unless` contain objects with `relation`, `query` and optional
`same`. A context query must capture `@context`. Every required relation must
hold; any matching exclusion drops the finding. Context matches are collected
once per rule and file.

- `in-file`: a context match exists anywhere in the file.
- `inside`: the context contains the finding's byte range, including equality.
- `contains`: the finding contains the context's range, including equality.
- `before`: the context ends before the finding starts. Both nodes need the
  same nearest ancestor whose kind is in the rule's required `scope` list.

`same: {"binding": "alias"}` compares the main query's `@binding` text with
the context query's `@alias` text. Optional captures missing from a match do not
compare equal. Repeated captures compare in order.

This is one step of syntactic flow, not a proof of safety. It does not follow
long assignment chains, other files or callbacks. A preceding guard can match
without establishing which branch executes. These cases need review.

## Text options

`multiline`, `block` and `unlessLine` need `pattern`; `unlessFile` needs `pattern`
or `fileName`; `grammars` needs `query` or `nesting`; and `scope` needs a `before`
relation; other combinations are refused.

Text rules use byte regexes. Regex compilation has a 1 MiB program-size limit.
By default patterns run separately on each line. `multiline: true` runs them on
the whole file with multiline anchors enabled; use `(?s)` to let `.` cross lines.

`block` is a header regex. It limits matching to the text after the header
match and subsequent deeper-indented lines, including blank lines. A sibling
key ends the block. A leading list marker does not lower the header key's
indentation. Line patterns still run separately on each line of a block;
multiline patterns run on each complete block.

`unlessLine` drops a finding when its line matches the regex. `unlessFile`
drops the rule in a matching file. Inline regex flags work in both.

`value` names a pattern group through `capture`. It can require `minLength`,
`minEntropy` (Shannon entropy in bits per character), `letterAndDigit`, and
`notMatch` (an excluded byte shape). Length and entropy count characters;
invalid UTF-8 in a captured value uses replacement characters. Every pattern
must declare the group; a match without that optional group is dropped.

## Ignores

```text
// adlc-lint-ignore sample-call -- This fixture exercises the documented fallback behavior
# adlc-lint-ignore-file sample-call,other-rule -- This generated sample tests the recovery path
```

Comment marks are `//`, `#`, `/*`, `<!--`, `--` and `;`, at the start of a line
or after whitespace. A block comment can also follow `{`, with optional whitespace,
when the brace starts the line or follows whitespace or `>`.
A mark immediately after a backtick, including a backtick before `{/*`, does not count.
A block comment's reason ends at the first `*/`; a closing `-->` is also stripped.
An ignore in a string can count;
the review listing makes it visible.

A trailing comment targets its own line. A standalone comment targets the next
nonblank line that is not another standalone ignore, so ignores can stack. `-file` covers
the whole file. There is no wildcard. Other tools' disable comments never
suppress a finding here.

In JSX, `{/* … */}` targets the next line, not the whole element. Put an ignore
right above the flagged attribute line, using `/* … */` between attributes:

```tsx
const view = <div
  /* adlc-lint-ignore raw-html-prop -- This fixture checks trusted server markup */
  dangerouslySetInnerHTML={{ __html: markup }}
/>;
```

A reason needs at least four words containing letters or digits and at least
twenty characters. A stock phrase repeated or padded only with filler words does not count.
Missing or weak reasons, unknown rule ids and attempts to ignore
`ignore-needs-reason` or `lint-incomplete` produce `ignore-needs-reason`.
Neither error can be suppressed.
Invalid ignores do not suppress findings. A valid ignore that suppresses nothing
produces `ignore-unused` advice. Only an ignore already used by another finding
can suppress unused advice; unused advice alone cannot mark an ignore as used.
Ignore problems count only on changed comment
lines. Usage is computed against all findings, before changed-line filtering.

## Changed lines, limits and reports

Lines and columns are one-based; columns count characters. `Input.changed: None`
means every line. A query or nesting finding counts when any line in its node
range changed. A text or file-name finding counts only on its own line.

Default limits are five seconds per parse, a shared five-second query budget
per file, and 4 MiB for text rules. Query cancellation produces an error
`lint-incomplete` at line 1 of a changed file. A non-UTF-8 file
that needs a syntax check does too. A changed file above the text limit produces
one `lint-incomplete` error when any error-severity text rule selects it. If only
advice text rules select it, it produces advice instead. Both add a `skipped`
entry. No selected text rule means no size finding. A file at exactly the limit
is scanned. The fix names splitting the file. These engine findings count
when any line changed, not just line 1.
The common rules exclude lockfile, binary and generated names from text-size
findings. Other JSON files still select error text rules. `Input.renamed_from`
holds a pure rename's source path and that source's own test-file flag. The packs
set it only after comparing content and mode with the source on the base, using
changed-line normalization and refusing clean-filter paths. A rename plus an edit
or mode change, and a copy, do not qualify.
Each text rule selecting the new path skips its size finding only if the same
document and rule also select the source path, including its test-file flag.
Every document counts. An uncovered error rule produces an error; only uncovered
advice rules produce advice. Renaming a lockfile to source, or a test to non-test
source, can add rules and keep the size finding. Selection does not prove the
base content was scanned. The `skipped` entry stays; other rules still run.

[`adlc.lint-report/1`](schema/adlc.lint-report-1.schema.json) holds `findings`,
`ignores`, `listed` and `skipped`, sorted by path and location, then rule.
Ignores include rules, reason, target, scope and whether they were used. They
appear when their comment or target changed, or when a file ignore covers a
changed file. Findings of `listed` rules also appear in `listed`, even when a
valid own ignore suppresses them.

`listing()` needs no grammars. It returns own ignores and changed findings of
`listed` [common rules](rules/common.json) for a review packet. Blanket disable
directives are errors; named exceptions are advice. Both are listed. A named Rust
`allow` attribute with a `reason =` argument produces neither advice nor listing
entries. A blanket Rust allowance remains an error even with a reason.
The library has no CLI or exit codes.

## Tests

Engine tests share [one integration test binary](tests/engine/main.rs); later rule tests join this binary.

The [TypeScript and TSX rules](../../packs/typescript/lint.json) run during static checks.
[Their tests](tests/engine/typescript_rules.rs) read the shared
[conformance vectors](../../conformance/vectors/lint).

These rules do not prove data flow. Request bindings are followed through one
declaration or assignment to a later call in the same function or program.
They do not cross functions or callbacks. Structural descent in request expressions,
wrapped path bindings and recursive merge calls stops after six syntax edges.
Guards are syntactic: a preceding check need not protect every branch.
The redirect rule does not cover `ctx` receivers or sources. A bare
`startsWith('/')` check does not validate a redirect target's origin.
SQL concatenation needs a string operand containing recognizable SQL; assembling
SQL keywords across separate strings is outside these rules.

The [Rust rules](../../packs/rust/lint.json) use the pack's grammar. Shell checks need
an explicit `Command::new` shell literal at the start of the receiver chain;
aliases, comments inside that constructor and separately built commands need review.
The positional-argument exemption covers sh-style `-c` forms only, not command text passed with `/C` or `-Command`.
The shell rule treats SCREAMING_CASE identifiers as constants and does not inspect their definitions.
Formatting checks do not expand macros. For `write!` and `writeln!`, the writer
expression can have up to six top-level named tokens before the first string.
Nested token trees count as one token. More complex writer expressions need review.
Safety notes can span consecutive sibling line comments immediately before the
unsafe block. A block comment or a note before intervening code does not exempt it.

Shared checks use text, not a workflow or shell parser. A checksum command anywhere
in a file exempts that file's downloads. A disabled checkout credential anywhere
in a file exempts its checkouts. Script input types and per-job permissions are
not resolved. Package runners are checked only in workflows, actions and shell
scripts. Credential literals in JSON need the token-format check; the named-value
heuristic excludes JSON because it cannot carry a local reasoned ignore.
File-name findings count only when line 1 changes (or the file is new). Edits to
other lines in an existing secret-named file do not produce a file-name finding.
Blanket disable comments are skipped in generated files only when a generated-file marker appears in the first five lines.
Markdown and MDX are not checked for disable comments, so `<!-- eslint-disable -->` in Markdown is not reported.
Disable-comment and URL-password rules also exclude the token-format rule's
lockfile, binary and generated names. Other JSON files stay selected.
The common `run-data-reference` rule checks changed lines outside `.adlc/`, tests included,
for text naming `.adlc/changes`, including paths split at path separators on one line.
It uses the union of both secret rules' excludes, including all `.json` files.
It cannot see references in `package.json` scripts, `tsconfig.json`, lockfiles,
images, `.wasm`, `.min.js`, `.min.css` or `.map` files. The name alone excludes a
file, whatever its content; see the exact globs in the [common rules](rules/common.json).
Text that only names the folder can use a reasoned ignore. When listed, these ignores
come first with their reason; the packet's entry cap never cuts them. They raise no signal.
The rule cannot see runtime assembly, escaped or encoded text,
names split inside a component, or link spellings that only some filesystems fold
(short names, stream suffixes or ignorable code points). It cannot see references,
symlinks or helpers already on the base. A line rule cannot see the three kept limits:
code under `.adlc/`, whole-folder reads at build time that never name `changes`, and multi-line splits.
Matching every `.adlc` mention would flag config reads and teach people to ignore the rule.
A new helper under `.adlc/` raises `trust-root-change`; one already on the base is a base problem.
Head gitlinks turn off the run-data patch-id exemption. Oversized files fail when
an error-severity text rule selects them, as described above.
See [contract 9.2](../../docs/contract.md#92-a-statement) for the trust-root checks and limits.
The separate [patch-id set](../../docs/contract.md#92-a-statement) covers reviewer answers for rounds 1 through 255, the `u8` counter's range that an owner's granted rounds can reach.
