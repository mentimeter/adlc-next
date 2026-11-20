Find missing or ineffective tests of the changed behavior. Check the spec and base review rules. Cite the affected changed source path and new-side line.

- Flag a test that needs a tool CI does not install and does not skip when it is missing outside CI. Also flag a test that skips when a required tool is missing in CI, or a filter or matcher that accepts an edge value it should reject, such as a bare `--`, an empty string or a lone `-`.
- Judge each new test against the behavior the change keeps, not just what it removes. Check its name against the repository's naming convention shown by the paths in `testNeighbors`; use only the listed names.
- Read `## Outside states` against the diff. Flag each state with no test and no reason, and flag a missing section if the diff touches an outside dependency. Check that each named test file actually exercises its listed state.

Return only the required findings JSON; do not invent finding ids.
