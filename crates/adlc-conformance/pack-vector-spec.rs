// Pack-specific conformance metadata, not language logic in the engine.
Spec {
    file: "mutator/typescript-test-repo.jsonl",
    id_prefix: "typescript-test-repo.",
    fields: &[
        req("repo", Ty::NonEmptyStr),
        req("op", Ty::OneOf(&["run-tests", "mutate"])),
        req("testCommand", Ty::NonEmptyStr),
        opt("changed", Ty::List),
        req("expect", Ty::Obj),
    ],
    check: check_test_repo,
}
