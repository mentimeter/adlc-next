# Export rows

## Intent
Keep exported rows readable.

## Done when
- Rows are exported.
  Even long ones.
- Empty input works.

## Out of scope
- Remote storage.

---

## Appendix
### Checks
Check 1: `cargo test`
Check 2: `EMPTY_INPUT=1 cargo test`
