# Export rows

## Intent
Keep exported rows readable.

## Done when
7. Rows are exported with the
   same message as a single row.
8. Empty input works.

## Out of scope
- Remote storage.

---

## Appendix
### Checks
Check 1: `cargo test`
Check 2: `EMPTY_INPUT=1 cargo test`
