# Export rows

## Intent
Keep exported rows readable.

## Done when
Rows are exported.
Empty input works.

## Behavior choices
- Rows export as plain text.

## Out of scope
- Remote storage.

---

## Appendix

### Changes
Add a text writer.

### Implementation choices
- Reuse the existing line writer.

### Test plan
One test per outcome.

### Checks
Check 1: `cargo test`
Check 2: `EMPTY_INPUT=1 cargo test`
