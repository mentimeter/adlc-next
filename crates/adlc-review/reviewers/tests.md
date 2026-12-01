Find missing or ineffective tests of the changed behavior. Check the spec and base review rules. Cite the affected changed source path and new-side line.

- Flag a test that needs a tool CI does not install and does not skip when it is missing outside CI. Also flag a test that skips when a required tool is missing in CI, or a filter or matcher that accepts an edge value it should reject, such as a bare `--`, an empty string or a lone `-`.
- Flag a new test that only checks the wording of docs or copy, such as a Markdown file. It repeats the text and proves no behavior.
- Judge each new test against the behavior the change keeps, not just what it removes. Check its name against the repository's naming convention shown by the paths in `testNeighbors`; use only the listed names.
- Each file in `mutationTests` was added or extended at mutation. Mutation must put the tests that kill surviving mutants in new test files, or add them to a test file that this run created at test-first without a change to its frozen lines. Do not flag such a file because it is a new file, because it grew at mutation, or because the spec's test plan does not list it. Still judge its tests and its name.
- Compare each `changedTests` file's diff with its reason. Flag changes that go beyond the reason, such as a removed or weakened assertion when the reason is a rename. For this check cite the test file, not the source file, and a new-side line.
- Treat `testMoveCandidates` as possible destinations for the listed missing sources, not proven renames. Compare each candidate's diff with the matching source reasons in `changedTests`. Earlier context may include a source's earlier diff; use it to judge the relationship. Do not assume the candidate was approved.
- Read `## Outside states` against the diff. Flag each state with no test and no reason, and flag a missing section if the diff touches an outside dependency. Check that each named test file actually exercises its listed state.

Return only the required findings JSON; do not invent finding ids.
