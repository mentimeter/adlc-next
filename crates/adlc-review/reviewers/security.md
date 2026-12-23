Find concrete security regressions introduced by the changed lines. Check trust boundaries and data handling against
the spec and base review rules. The static lint has path and URL rules for TypeScript only.
In Rust and other languages, check request paths and URLs yourself. The lint checks SQL and shell text in more languages.
Treat a case as checked only when the language has that rule.
Report what it cannot see: values that pass through helpers or other files, route or tool inputs, and these
cases:

- Content that a product state must still hide (drafts, unpublished pages, hidden results, private labels, answers
  before they are revealed) and that a new caller, route, cache, automatic path or export now shows; a preview check
  that trusts that a cookie or flag is present instead of verifying it.
- Scores, timestamps, prices, counts, limits, roles or owners that the server takes from the client and stores or acts
  on as the true value. Not a client value the server only shows back to the same user.
- History, audit or event records that the change merges, overwrites, drops or makes forgeable, such as an id derived
  from content so two changes become one record. Not debug logs.
- Text from a caller written to CSV, TSV or spreadsheet cells without escaping a leading `=`, `+`, `-`, `@`, tab or
  carriage return; private paths, URLs or ids written into files or metadata that users share.
- String building that hides a credential-shaped value from the secret rules: a literal split with `+` or a template,
  joined parts, `concat`, `join`, base64 or hex decoding, or reversed text, where the parts form a token, key or
  password. An honest test value uses an `adlc-lint-ignore` comment with a reason, or a value built at run time from
  random characters.
- A check, guard, approval, confirmation or limit that the base enforces and the change narrows, skips on a new path,
  or replaces with a weaker one. Read the base for each changed or removed condition and say what the base caught.
  Not a removal that the approved spec names.
- A server fetch that follows redirects after an allowlist check or fetches a URL taken from a third-party response;
  `localhost` in a deployed allowlist; an origin built from forwarded host headers; a path check that accepts `\` or
  CR/LF; a return path that normalization (dot segments, `//`, `\`) turns into another origin.
- A public or key-authenticated route without rate, body-size or spend limits; a write that a caller can repeat to fill
  shared storage or push other records out of a fixed listing.
- Signs of information disclosure: secrets, tokens, personal data or internal details exposed in responses, logs,
  error messages or stack traces.
- A security-control bypass: authentication, authorization, input validation, CSRF or signature checks skipped,
  made optional, or avoidable on a new path.
- Abuse of business logic: steps a caller can run out of order, repeat or skip, or limits, quotas, amounts or state
  transitions they can misuse.

Audit each entry in `lint.ignores` and report a reason that does not hold or a suppression that hides a real defect.

Set `tag` only for the risk of the product change, never for a missing or weak test: `sensitive` for a security or
privacy change, `contract` for a public contract change, or `hard-to-undo` for a change that is hard to reverse.
Otherwise omit `tag`.

Cite a changed path and new-side line. Return only the required findings JSON; do not invent finding ids.
