# Render Markdown links in the Done-when table of the run report

## Intent

The owner reads the Done-when table on the run report page in the pull request's Artifacts tab. A Done-when item often links a file, but the link shows as raw Markdown text. The table cells must show the item's Markdown formatting, links included.

## Done when

1. On the run report page, a Done-when item with `[label](https://…)` shows as a link with its label. Bold and code spans in the same item stay formatted. A link in a code span, or to an address that is not `http://` or `https://`, stays text.

## Behavior choices

- The change adds web links only. Lists, images and code blocks stay text.
- The record cell reads the same Markdown as the promise cell.

## Out of scope

- Other parts of the run report page, such as the questions table and the finding text.
- Lists and images in a Done-when item.

## Changed tests

- `crates/adlc/src/pull_request_step/run_report.rs`: the Done-when test gets a spec item with bold, code, web links, a link in a code span and an `ftp` link.

---

## Appendix

### Links

- `image-1.png`: attached to the request, not readable here. The request text names the Done-when items in the Artifacts tab.

### Changes

- [`crates/adlc/src/pull_request_step/report_markdown.rs`](https://github.com/mentimeter/adlc-next/blob/65363783ba6c164cfd91d42f0bf8534d719a1af3/crates/adlc/src/pull_request_step/report_markdown.rs#L1-L4): add `inline_links` after [`inline`](https://github.com/mentimeter/adlc-next/blob/65363783ba6c164cfd91d42f0bf8534d719a1af3/crates/adlc/src/pull_request_step/report_markdown.rs#L72-L109). It calls `inline`, then turns each escaped `&#91;label&#93;(url)` with an `http(s)` URL into `<a href>`. It skips a match inside an open `<code>`. Check 1.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/65363783ba6c164cfd91d42f0bf8534d719a1af3/crates/adlc/src/pull_request_step/run_report.rs#L912-L920): the promise and record cells of the Done-when table call `inline_links` in place of `inline`. Check 1.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/65363783ba6c164cfd91d42f0bf8534d719a1af3/docs/contract.md?plain=1#L10469-L10471): the Done-when table rules say which Markdown the two cells read. No check: docs.

### Implementation choices

- The URL is already HTML-escaped, and the pattern accepts no space, `<`, `>` or quote, so the `href` needs no new escape.
- Other tables keep `inline`, so their text does not change.

### Test plan

- Unchanged: they test the block reader and the other page parts, which still call `inline` or `render`.
  - `crates/adlc/src/pull_request_step/report_markdown.rs`
  - `crates/adlc/src/pull_request_step/evidence_table.rs`
- Unchanged: it reads the run report and the table rows, but not the HTML of a cell.
  - `crates/adlc/src/pull_request_step/test_proof/tests.rs`

### Checks

Check 1: `cargo nextest run -p adlc an_answer_names_who_gave_it_and_how`
